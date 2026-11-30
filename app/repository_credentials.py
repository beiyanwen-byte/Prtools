"""Per-repository credentials in the current operating system's secure store.

Windows uses Credential Manager, Linux/WSL uses Secret Service via secret-tool,
macOS uses its native Keychain. No cross-platform bridge or plaintext fallback.
"""

from __future__ import annotations

import ctypes
import os
import re
import shutil
import subprocess
import sys

import windows_repository_credentials as windows_credentials

CredentialStorageError = windows_credentials.CredentialStorageError
_SERVICE = "GitHubPRDesk:github.com"
_TOKEN_RE = re.compile(r"[!-~]{1,8192}")


def _repository(repository):
    windows_credentials._target(repository)  # Validate the canonical GitHub identity.
    return repository.casefold()


def _linux_request(operation, repository, token=None):
    executable = shutil.which("secret-tool")
    if not executable:
        raise CredentialStorageError("Linux Secret Service is unavailable. Install libsecret-tools and unlock a keyring.")
    attributes = ["application", "GitHubPRDesk", "repository", _repository(repository)]
    command = ([executable, "lookup", *attributes] if operation == "read" else
               [executable, "store", "--label=GitHub PR Desk", *attributes])
    try:
        result = subprocess.run(command, input=token if operation == "save" else None,
                                capture_output=True, text=True, encoding="utf-8", errors="replace",
                                timeout=20, check=False)
    except (OSError, subprocess.SubprocessError):
        raise CredentialStorageError("Linux Secret Service is unavailable or locked; unlock the keyring and try again.") from None
    if operation == "read" and result.returncode == 1 and not result.stdout and not result.stderr:
        return None
    if result.returncode:
        raise CredentialStorageError("Linux Secret Service is unavailable or locked; unlock the keyring and try again.")
    if operation == "save":
        return None
    value = result.stdout.rstrip("\r\n")
    if not _TOKEN_RE.fullmatch(value):
        raise CredentialStorageError("The saved credential is invalid.")
    return value


def _mac_api():
    try:
        security = ctypes.CDLL("/System/Library/Frameworks/Security.framework/Security")
        core = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
        ptr = ctypes.c_void_p
        uint = ctypes.c_uint32
        security.SecKeychainFindGenericPassword.argtypes = [ptr, uint, ctypes.c_char_p, uint, ctypes.c_char_p,
                                                            ctypes.POINTER(uint), ctypes.POINTER(ptr), ctypes.POINTER(ptr)]
        security.SecKeychainFindGenericPassword.restype = ctypes.c_int32
        security.SecKeychainAddGenericPassword.argtypes = [ptr, uint, ctypes.c_char_p, uint, ctypes.c_char_p,
                                                           uint, ptr, ctypes.POINTER(ptr)]
        security.SecKeychainAddGenericPassword.restype = ctypes.c_int32
        security.SecKeychainItemModifyAttributesAndData.argtypes = [ptr, ptr, uint, ptr]
        security.SecKeychainItemModifyAttributesAndData.restype = ctypes.c_int32
        security.SecKeychainItemFreeContent.argtypes = [ptr, ptr]
        security.SecKeychainItemFreeContent.restype = ctypes.c_int32
        core.CFRelease.argtypes = [ptr]
        core.CFRelease.restype = None
        return security, core
    except (OSError, AttributeError):
        raise CredentialStorageError("macOS Keychain is unavailable.") from None


def _mac_request(operation, repository, token=None):
    service = _SERVICE.encode("utf-8")
    account = _repository(repository).encode("utf-8")
    security, core = _mac_api()
    length, content, item = ctypes.c_uint32(), ctypes.c_void_p(), ctypes.c_void_p()
    status = security.SecKeychainFindGenericPassword(None, len(service), service, len(account), account,
                                                       ctypes.byref(length), ctypes.byref(content), ctypes.byref(item))
    try:
        if status == -25300:  # errSecItemNotFound
            if operation == "read":
                return None
        elif status != 0:
            raise CredentialStorageError("macOS Keychain is unavailable or locked.")
        if operation == "read":
            if not content.value or not 0 < length.value <= 8192:
                raise CredentialStorageError("The saved credential is invalid.")
            try:
                saved = ctypes.string_at(content, length.value).decode("ascii")
            except UnicodeError:
                raise CredentialStorageError("The saved credential is invalid.") from None
            if not _TOKEN_RE.fullmatch(saved):
                raise CredentialStorageError("The saved credential is invalid.")
            return saved
        encoded = token.encode("ascii")
        buffer = ctypes.create_string_buffer(encoded)
        added = ctypes.c_void_p()
        try:
            if status == -25300:
                result = security.SecKeychainAddGenericPassword(None, len(service), service, len(account), account,
                                                                  len(encoded), buffer, ctypes.byref(added))
            else:
                result = security.SecKeychainItemModifyAttributesAndData(item, None, len(encoded), buffer)
            if result != 0:
                raise CredentialStorageError("macOS Keychain could not save this credential.")
        finally:
            ctypes.memset(buffer, 0, ctypes.sizeof(buffer))
            if added.value:
                core.CFRelease(added)
    finally:
        if content.value:
            security.SecKeychainItemFreeContent(None, content)
        if item.value:
            core.CFRelease(item)


def read(repository):
    _repository(repository)
    if os.name == "nt":
        return windows_credentials.read(repository)
    if sys.platform == "darwin":
        return _mac_request("read", repository)
    if sys.platform.startswith("linux"):
        return _linux_request("read", repository)
    raise CredentialStorageError("A secure credential store is unavailable on this platform.")


def save(repository, token):
    _repository(repository)
    if not isinstance(token, str) or not _TOKEN_RE.fullmatch(token):
        raise CredentialStorageError("The credential is invalid.")
    if os.name == "nt":
        return windows_credentials.save(repository, token)
    if sys.platform == "darwin":
        return _mac_request("save", repository, token)
    if sys.platform.startswith("linux"):
        return _linux_request("save", repository, token)
    raise CredentialStorageError("A secure credential store is unavailable on this platform.")
