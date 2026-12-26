"""MiniMax Chat Completions (OpenAI format), streamed, with images.

`minimax:MiniMax-M3` runs with thinking off, so the first command comes sooner.
MiniMax-M4 and MiniMax-M3.1-Flash cannot turn thinking off: they get the lowest
effort (or config `reasoning_effort`) and extra output room for it. Audio is a
separate service: `--stt minimax:asr-1.0` (audio/stt.py).

https://platform.minimax.io/docs/api-reference/text-openai-api"""

from __future__ import annotations

from typing import Sequence

from .base import Frame, Message, ProviderError
from .openai_compatible import OpenAICompatibleProvider

# Models that accept thinking: disabled. Others answer HTTP 400 to it.
THINKING_OPTIONAL = frozenset({"minimax-m3"})
LOWEST_EFFORT = "low"
# Thinking counts toward the output limit; without room for it a reply can end
# before its first command.
THINKING_TOKENS = 4096


class MiniMaxProvider(OpenAICompatibleProvider):
    vendor = "minimax"

    def headers(self) -> dict[str, str]:
        if not self._key:
            raise ProviderError("no MiniMax API key (set MINIMAX_API_KEY)")
        return super().headers()

    def payload(self, messages: list[Message], images: Sequence[Frame], max_tokens: int) -> dict:
        base = super().payload(messages, images, max_tokens)
        kept = {k: v for k, v in base.items() if k not in ("max_tokens", "reasoning_effort")}
        common = {**kept, "temperature": 1}  # the only value MiniMax models take
        if self.model.lower() in THINKING_OPTIONAL:
            return {**common, "max_completion_tokens": max_tokens, "thinking": {"type": "disabled"}}
        return {
            **common,
            "max_completion_tokens": max_tokens + THINKING_TOKENS,
            "reasoning_effort": self.reasoning_effort or LOWEST_EFFORT,
        }


def create(model: str, config) -> MiniMaxProvider:
    return MiniMaxProvider(
        model, config.api_key("minimax"), config.base_url("minimax"), reasoning_effort=config.reasoning_effort
    )
