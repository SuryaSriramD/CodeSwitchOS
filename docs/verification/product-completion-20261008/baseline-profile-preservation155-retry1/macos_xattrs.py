"""Bounded, read-only Darwin xattr calls for the one-shot preservation tool.

The caller must reject symbolic-link entries and retain its own identity checks.
XATTR_NOFOLLOW protects the final component; it does not establish path custody.
Query/read size drift is an error, never an implicit retry or truncated result.
"""

import ctypes
import errno
import os
import sys


if sys.platform != "darwin":
    raise RuntimeError("This helper implements only the Darwin xattr ABI")

XATTR_NOFOLLOW = 0x0001
XATTR_MAXNAMELEN = 127
MAX_LIST_BYTES = 1024 * 1024
MAX_VALUE_BYTES = 1024 * 1024 * 1024

_libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
_listxattr = _libc.listxattr
_listxattr.argtypes = [ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int]
_listxattr.restype = ctypes.c_ssize_t
_getxattr = _libc.getxattr
_getxattr.argtypes = [
    ctypes.c_char_p,
    ctypes.c_char_p,
    ctypes.c_void_p,
    ctypes.c_size_t,
    ctypes.c_uint32,
    ctypes.c_int,
]
_getxattr.restype = ctypes.c_ssize_t


def _path_bytes(path, follow_symlinks, max_bytes):
    if follow_symlinks is not False:
        raise ValueError("Only follow_symlinks=False is supported")
    if type(max_bytes) is not int or not 0 <= max_bytes <= sys.maxsize:
        raise ValueError("max_bytes must be a nonnegative native-sized integer")
    encoded = os.fsencode(path)
    if b"\0" in encoded:
        raise ValueError("Embedded NUL in path")
    return encoded


def _checked_size(result, path, max_bytes):
    if result < 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), os.fspath(path))
    if result > max_bytes:
        raise OSError(errno.EFBIG, "Extended attribute exceeds the byte bound", os.fspath(path))
    return result


def _exact_result(buffer, expected, actual, path):
    if actual != expected:
        raise OSError(errno.EAGAIN, "Extended attribute size changed during read", os.fspath(path))
    return buffer.raw if buffer is not None else b""


def listxattr(path, *, follow_symlinks=False, max_bytes=MAX_LIST_BYTES):
    """Return names from a bounded complete NUL-separated Darwin name list."""
    encoded = _path_bytes(path, follow_symlinks, max_bytes)
    size = _checked_size(_listxattr(encoded, None, 0, XATTR_NOFOLLOW), path, max_bytes)
    buffer = ctypes.create_string_buffer(size) if size else None
    actual = _checked_size(_listxattr(encoded, buffer, size, XATTR_NOFOLLOW), path, max_bytes)
    raw = _exact_result(buffer, size, actual, path)
    if not raw:
        return []
    names = raw[:-1].split(b"\0")
    if raw[-1:] != b"\0" or any(not name or len(name) > XATTR_MAXNAMELEN for name in names) or len(set(names)) != len(names):
        raise OSError(errno.EIO, "Malformed extended attribute name list", os.fspath(path))
    return [os.fsdecode(name) for name in names]


def getxattr(path, name, *, follow_symlinks=False, max_bytes=MAX_VALUE_BYTES):
    """Return exact raw value bytes after checking the size before allocation."""
    encoded = _path_bytes(path, follow_symlinks, max_bytes)
    attribute = os.fsencode(name)
    if not attribute or len(attribute) > XATTR_MAXNAMELEN or b"\0" in attribute:
        raise ValueError("Invalid extended attribute name")
    size = _checked_size(_getxattr(encoded, attribute, None, 0, 0, XATTR_NOFOLLOW), path, max_bytes)
    buffer = ctypes.create_string_buffer(size) if size else None
    actual = _checked_size(_getxattr(encoded, attribute, buffer, size, 0, XATTR_NOFOLLOW), path, max_bytes)
    return _exact_result(buffer, size, actual, path)
