"""Windows: can anyone but this user or the system change a file?

The counterpart of the POSIX owner and mode check in chatgpt.py. It fails
closed: a file whose owner or ACL cannot be read, that has no ACL (everyone
may write), or that has an entry type not understood here is not trusted."""

from __future__ import annotations

from pathlib import Path
from typing import Any

# Accounts that can already change anything on the computer.
TRUSTED_SIDS = frozenset(
    {
        "S-1-5-18",  # SYSTEM
        "S-1-5-32-544",  # Administrators
        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",  # TrustedInstaller
    }
)
ACCESS_ALLOWED, ACCESS_DENIED = 0, 1
INHERIT_ONLY = 0x08  # applies to children, not to this file or folder
# Any right that changes, replaces or re-permissions the object: write data,
# append, write extended attributes, delete child, write attributes, DELETE,
# WRITE_DAC, WRITE_OWNER, MAXIMUM_ALLOWED, GENERIC_ALL, GENERIC_WRITE.
CHANGE_RIGHTS = 0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x10000 | 0x40000 | 0x80000 | 0x2000000 | 0x10000000 | 0x40000000


def current_user_sid() -> Any:
    import win32api
    import win32security as sec

    token = sec.OpenProcessToken(win32api.GetCurrentProcess(), sec.TOKEN_QUERY)
    try:
        return sec.GetTokenInformation(token, sec.TokenUser)[0]
    finally:
        token.Close()


def _entry_is_safe(ace: tuple, trusted: frozenset[str], to_text: Any) -> bool:
    (kind, flags), mask = ace[0], ace[1]
    if flags & INHERIT_ONLY or kind == ACCESS_DENIED:
        return True
    if kind != ACCESS_ALLOWED:
        return False
    return not (mask & CHANGE_RIGHTS) or to_text(ace[2]) in trusted


def only_trusted_can_change(path: Path) -> bool:
    """True when `path` belongs to this user or the system and no one else
    holds a right that changes it."""
    try:
        import pywintypes
        import win32security as sec
    except ImportError:
        return False
    try:
        text = sec.ConvertSidToStringSid
        trusted = TRUSTED_SIDS | {text(current_user_sid())}
        wanted = sec.OWNER_SECURITY_INFORMATION | sec.DACL_SECURITY_INFORMATION
        info = sec.GetNamedSecurityInfo(str(path), sec.SE_FILE_OBJECT, wanted)
        owner, acl = info.GetSecurityDescriptorOwner(), info.GetSecurityDescriptorDacl()
        if owner is None or acl is None or text(owner) not in trusted:
            return False
        return all(_entry_is_safe(acl.GetAce(i), trusted, text) for i in range(acl.GetAceCount()))
    except (pywintypes.error, OSError, ValueError, TypeError, IndexError):
        return False
