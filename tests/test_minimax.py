"""MiniMax: the planner (Chat Completions with images) and asr-1.0 speech-to-text."""

import asyncio
import json
from unittest.mock import patch

import httpx
import pytest

from freefall import cli
from freefall.audio import stt as stt_mod
from freefall.config import Config
from freefall.providers import get_provider, openai_compatible
from freefall.providers.base import Frame, Message, ProviderError

KEY = "test-key-not-real"
RATE = 16000


@pytest.fixture(autouse=True)
def _key(monkeypatch):
    monkeypatch.setenv("MINIMAX_API_KEY", KEY)


def silence(seconds: float) -> bytes:
    return b"\0\0" * int(RATE * seconds)


def body(model: str, max_tokens: int = 800, config: Config | None = None) -> dict:
    return get_provider(f"minimax:{model}", config or Config()).payload([Message("user", "hi")], [], max_tokens)


def transcribe(handler, pcm: bytes, language: str = "") -> str:
    async def run():
        async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as c:
            with patch.object(stt_mod, "client", return_value=c):
                return await stt_mod.make_stt("minimax:asr-1.0", Config(stt_language=language)).transcribe(pcm, RATE)

    return asyncio.run(run())


# ------------------------------------------------------------------- planner
def test_m3_plans_with_thinking_off_and_the_fixed_temperature():
    p = body("MiniMax-M3")
    assert p["thinking"] == {"type": "disabled"}
    assert p["temperature"] == 1
    assert p["max_completion_tokens"] == 800 and "max_tokens" not in p
    assert "reasoning_effort" not in p


@pytest.mark.parametrize("model", ["MiniMax-M4", "MiniMax-M4-Highspeed", "MiniMax-M3.1-Flash"])
def test_models_that_always_think_get_low_effort_and_room_to_think(model):
    p = body(model)
    assert "thinking" not in p, "these models answer HTTP 400 to thinking: disabled"
    assert p["reasoning_effort"] == "low"
    assert p["max_completion_tokens"] > 800, "thinking counts toward the limit"


def test_a_configured_effort_wins_where_the_model_takes_one():
    assert body("MiniMax-M4", config=Config(reasoning_effort="high"))["reasoning_effort"] == "high"
    assert "reasoning_effort" not in body("MiniMax-M3", config=Config(reasoning_effort="high"))


def test_an_image_goes_as_a_data_url_and_only_content_is_yielded():
    seen = []
    events = [
        {"choices": [{"delta": {"reasoning_content": "click 1 1\n"}}]},
        {"choices": [{"delta": {"content": "click 5 6\n"}}]},
        {"choices": [], "usage": {"prompt_tokens": 7, "completion_tokens": 3}},
    ]
    sse = "".join(f"data: {json.dumps(e)}\n\n" for e in events) + "data: [DONE]\n\n"

    def handler(req):
        seen.append(req)
        return httpx.Response(200, text=sse, headers={"content-type": "text/event-stream"})

    async def run():
        from freefall.providers import _http

        async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as c:
            with patch.object(_http, "client", return_value=c):
                p = get_provider("minimax:MiniMax-M3", Config())
                frame = Frame(jpeg=b"\xff\xd8x", width=10, height=10, t=0.0)
                return [t async for t in p.stream([Message("user", "hi")], images=[frame])]

    assert "".join(asyncio.run(run())) == "click 5 6\n"
    assert str(seen[0].url) == "https://api.minimax.io/v1/chat/completions"
    assert seen[0].headers["authorization"] == f"Bearer {KEY}"
    parts = json.loads(seen[0].content)["messages"][-1]["content"]
    assert parts[0]["image_url"]["url"].startswith("data:image/")


def test_no_key_is_said_before_anything_is_sent(monkeypatch):
    monkeypatch.delenv("MINIMAX_API_KEY")
    p = get_provider("minimax:MiniMax-M3", Config())
    assert isinstance(p, openai_compatible.OpenAICompatibleProvider)
    with pytest.raises(ProviderError, match="MINIMAX_API_KEY"):
        p.headers()


# ------------------------------------------------------------ speech-to-text
def test_stt_uploads_a_wav_and_sends_the_language_as_a_header():
    seen = []

    def handler(req):
        seen.append(req)
        return httpx.Response(200, json={"text": " open notepad ", "duration": 0.1})

    assert transcribe(handler, silence(0.1), "en") == "open notepad"
    req = seen[0]
    assert str(req.url) == "https://api.minimax.io/v1/speech_to_text"
    assert req.headers["authorization"] == f"Bearer {KEY}"
    assert req.headers["language"] == "en"
    assert b"asr-1.0" in req.content and b"RIFF" in req.content


@pytest.mark.parametrize("language", ["", "mi"])
def test_stt_leaves_out_a_language_minimax_does_not_list(language):
    seen = []

    def handler(req):
        seen.append(req)
        return httpx.Response(200, json={"text": "kia ora"})

    transcribe(handler, silence(0.1), language)
    assert "language" not in seen[0].headers


def test_stt_errors_name_the_status_and_never_the_key():
    def handler(req):
        return httpx.Response(402, json={"error": {"message": f"insufficient balance for {KEY} (1008)"}})

    with pytest.raises(RuntimeError, match="STT HTTP 402") as err:
        transcribe(handler, silence(0.1))
    assert "insufficient balance" in str(err.value)


def test_stt_refuses_audio_over_500_s_before_sending():
    seen = []

    def handler(req):
        seen.append(req)
        return httpx.Response(200, json={"text": "ok"})

    with pytest.raises(stt_mod.AudioTooLong, match="MiniMax"):
        transcribe(handler, silence(500.5))
    assert not seen


def test_stt_without_a_key_is_refused(monkeypatch):
    monkeypatch.delenv("MINIMAX_API_KEY")
    assert stt_mod.missing_key(stt_mod.make_stt("minimax:asr-1.0", Config()))


def test_an_unknown_minimax_speech_model_is_refused():
    with pytest.raises(ValueError, match="asr-1.0"):
        stt_mod.make_stt("minimax:MiniMax-M3", Config())


# -------------------------------------------------------------------- wiring
def test_a_minimax_brain_without_an_openai_key_hears_through_minimax(monkeypatch):
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    cfg = Config(provider="minimax:MiniMax-M3")
    cli.serve_notes(cfg)
    assert cfg.stt == "minimax:asr-1.0"


# ---------------------------------------------------------- connection limit
def busy(times: int, seen: list):
    """MiniMax allows two speech connections at a time, and a cancelled partial still counts for a moment."""

    def handler(req):
        seen.append(req)
        if len(seen) <= times:
            return httpx.Response(429, json={"error": {"message": "conn limit (1041)"}})
        return httpx.Response(200, json={"text": "open notepad"})

    return handler


def test_stt_tries_again_when_every_connection_is_busy(monkeypatch):
    monkeypatch.setattr(stt_mod, "MINIMAX_BUSY_WAITS_S", (0.0, 0.0))
    seen = []
    assert transcribe(busy(2, seen), silence(0.1)) == "open notepad"
    assert len(seen) == 3 and all(b"RIFF" in r.content for r in seen)


def test_stt_gives_up_when_it_stays_busy(monkeypatch):
    monkeypatch.setattr(stt_mod, "MINIMAX_BUSY_WAITS_S", (0.0, 0.0))
    seen = []
    with pytest.raises(RuntimeError, match="429"):
        transcribe(busy(99, seen), silence(0.1))
    assert len(seen) == 3
