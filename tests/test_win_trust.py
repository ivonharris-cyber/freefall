"""Windows: whether a CLI may be run, from the file's real owner and ACL."""

import sys

import pytest

if sys.platform != "win32":
    pytest.skip("Windows ACLs", allow_module_level=True)

import ntsecuritycon as con
import win32security as sec

from freefall.providers import _win_trust, chatgpt

EVERYONE = "S-1-1-0"
STRANGER = "S-1-5-21-1-2-3-1234"


def set_acl(path, *extra, null=False):
    """This user has full control, plus (sid, mask) entries; nothing is inherited."""
    acl = sec.ACL()
    acl.AddAccessAllowedAce(sec.ACL_REVISION, con.FILE_ALL_ACCESS, _win_trust.current_user_sid())
    for sid, mask in extra:
        acl.AddAccessAllowedAce(sec.ACL_REVISION, mask, sec.ConvertStringSidToSid(sid))
    info = sec.DACL_SECURITY_INFORMATION | sec.PROTECTED_DACL_SECURITY_INFORMATION
    sec.SetNamedSecurityInfo(str(path), sec.SE_FILE_OBJECT, info, None, None, None if null else acl, None)


@pytest.fixture
def exe(tmp_path):
    folder = tmp_path / "bin"
    folder.mkdir()
    path = folder / "codex.exe"
    path.write_bytes(b"MZ")
    set_acl(folder)
    set_acl(path)
    return path


def test_a_file_only_this_user_can_change_is_trusted(exe):
    assert chatgpt.ownership_issue() is None
    assert chatgpt.trusted_executable(exe) == str(exe)


def test_others_may_read_it(exe):
    set_acl(exe, (EVERYONE, con.FILE_GENERIC_READ | con.FILE_GENERIC_EXECUTE))
    assert chatgpt.trusted_executable(exe) == str(exe)


@pytest.mark.parametrize("sid", [EVERYONE, STRANGER])
@pytest.mark.parametrize(
    "mask", [con.FILE_WRITE_DATA, con.FILE_APPEND_DATA, con.DELETE, con.WRITE_DAC, con.WRITE_OWNER, con.GENERIC_ALL]
)
def test_a_file_someone_else_can_change_is_refused(exe, sid, mask):
    set_acl(exe, (sid, mask))
    assert chatgpt.trusted_executable(exe) is None


def test_a_folder_someone_else_can_swap_files_in_is_refused(exe):
    set_acl(exe.parent, (EVERYONE, con.FILE_DELETE_CHILD | con.FILE_ADD_FILE))
    assert chatgpt.trusted_executable(exe) is None


def test_a_file_without_an_acl_is_refused(exe):
    set_acl(exe, null=True)
    assert chatgpt.trusted_executable(exe) is None


def test_a_script_wrapper_is_never_run(exe):
    for name in ("codex", "codex.cmd", "codex.ps1"):
        wrapper = exe.parent / name
        wrapper.write_bytes(b"echo")
        set_acl(wrapper)
        assert chatgpt.trusted_executable(wrapper) is None, name


def test_a_missing_file_is_refused(tmp_path):
    assert not _win_trust.only_trusted_can_change(tmp_path / "gone.exe")


def test_npm_installs_are_found_by_their_native_exe(tmp_path):
    package = tmp_path / "AppData/Roaming/npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64"
    folder = package / "vendor/x86_64-pc-windows-msvc/bin"
    folder.mkdir(parents=True)
    native = folder / "codex.exe"
    native.write_bytes(b"MZ")
    set_acl(folder)
    set_acl(native)
    assert chatgpt.find_codex(None, env={}, home=tmp_path) == str(native)


def test_codex_gets_windows_basics_but_no_api_keys(exe):
    env = {"SYSTEMROOT": r"C:\Windows", "USERPROFILE": r"C:\Users\x", "OPENAI_API_KEY": "k", "MINIMAX_API_KEY": "k"}
    out = chatgpt.child_env(str(exe), env=env, home=exe.parent)
    assert out["SYSTEMROOT"] and out["USERPROFILE"]
    assert not {"OPENAI_API_KEY", "MINIMAX_API_KEY"} & set(out)
