"""One-shot operational preservation; no Store, key, restore or execution authority."""
import fcntl
from macos_xattrs import listxattr, getxattr
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
from datetime import datetime, timezone

ROOT = Path('/Volumes/HD-B1/HD-Projects/CodeSwitchOS')
PROFILE = Path('/Users/suryasriramduvvuri/Library/Application Support/dev.codeswitchos.desktop/verification-profiles/core-beta-20261005-0c05941-workbench')
UPGRADE_BACKUPS = PROFILE.with_name(PROFILE.name + '-upgrade-backups')
CACHE = Path('/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS')
EVIDENCE = ROOT / 'docs/verification/product-completion-20261008/baseline-profile-preservation155-retry1'
MAX_BYTES = 1024 * 1024 * 1024
MAX_ENTRIES = 10000

def digest(data):
    return hashlib.sha256(data).hexdigest()

def save(name, value):
    with (EVIDENCE / name).open('x') as file:
        json.dump(value, file, indent=2)
        file.write('\n')
        file.flush()
        os.fsync(file.fileno())

def identity(s):
    return (s.st_dev, s.st_ino, s.st_mode, s.st_size, s.st_mtime_ns, s.st_ctime_ns)

def holders():
    r = subprocess.run(['/usr/sbin/lsof', '-nP', '-t', '+D', str(PROFILE)], capture_output=True, text=True)
    if r.returncode not in (0, 1) or r.stderr.strip():
        raise RuntimeError('Open-file inspection was incomplete; no preservation accepted')
    pids = sorted(set(int(line) for line in r.stdout.splitlines() if line.strip()))
    if any(pid != os.getpid() for pid in pids):
        raise RuntimeError('Another process holds a file in the disposable profile')
    return pids

def inventory(root):
    rows, total = [], 0
    def visit(path):
        nonlocal total
        before = path.lstat()
        if stat.S_ISLNK(before.st_mode) or not (stat.S_ISDIR(before.st_mode) or stat.S_ISREG(before.st_mode)):
            raise RuntimeError('Unsupported profile entry; no external target is followed')
        if before.st_uid != os.getuid():
            raise RuntimeError('Unexpected profile entry owner')
        if len(rows) >= MAX_ENTRIES:
            raise RuntimeError('Preservation entry bound exceeded')
        row = {'path': str(path.relative_to(root)), 'kind': 'directory' if path.is_dir() else 'file', 'mode': stat.S_IMODE(before.st_mode)}
        attributes = {}
        for name in sorted(listxattr(path, follow_symlinks=False)):
            data = getxattr(path, name, follow_symlinks=False, max_bytes=MAX_BYTES - total)
            total += len(data)
            if total > MAX_BYTES:
                raise RuntimeError('Preservation byte bound exceeded')
            attributes[name] = {'bytes': len(data), 'sha256': digest(data)}
        row['xattrs'] = attributes
        rows.append(row)
        if stat.S_ISDIR(before.st_mode):
            for child in sorted(path.iterdir(), key=lambda child: child.name):
                visit(child)
        else:
            if before.st_nlink != 1:
                raise RuntimeError('Shared hard-linked entry requires separate review')
            total += before.st_size
            if total > MAX_BYTES:
                raise RuntimeError('Preservation byte bound exceeded')
            h = hashlib.sha256()
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
            with os.fdopen(fd, 'rb') as file:
                if identity(os.fstat(file.fileno())) != identity(before):
                    raise RuntimeError('Profile entry changed before read')
                for block in iter(lambda: file.read(1024 * 1024), b''):
                    h.update(block)
                if identity(os.fstat(file.fileno())) != identity(before):
                    raise RuntimeError('Profile entry changed during read')
            row.update({'bytes': before.st_size, 'sha256': h.hexdigest()})
        if identity(path.lstat()) != identity(before):
            raise RuntimeError('Profile entry changed during inventory')
    visit(root)
    return {'entries': rows, 'bytesIncludingXattrs': total}

EVIDENCE.mkdir(mode=0o700)
result = {'scope': 'Lock-held verified byte preservation of one known disposable verification profile; not authenticated application backup/restore, cold process settlement or native ownership', 'startedAt': datetime.now(timezone.utc).isoformat(), 'source': str(PROFILE), 'status': 'failed', 'upgradeBackupSibling': str(UPGRADE_BACKUPS)}
lock = None
try:
    if PROFILE.resolve(strict=True) != PROFILE or CACHE.resolve(strict=True) != CACHE:
        raise RuntimeError('Profile or private destination anchor is redirected')
    original_root = PROFILE.lstat()
    if not stat.S_ISDIR(original_root.st_mode) or original_root.st_uid != os.getuid():
        raise RuntimeError('Unexpected profile directory')
    lock_path = PROFILE / 'application.lock'
    lock = os.open(lock_path, os.O_RDONLY | os.O_NOFOLLOW)
    original_lock = os.fstat(lock)
    if not stat.S_ISREG(original_lock.st_mode) or original_lock.st_nlink != 1:
        raise RuntimeError('Unexpected original application.lock')
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    def check_lock():
        if identity(PROFILE.lstat()) != identity(original_root) or identity(lock_path.lstat()) != identity(original_lock) or identity(os.fstat(lock)) != identity(original_lock):
            raise RuntimeError('Original directory or application.lock changed')
        try:
            UPGRADE_BACKUPS.lstat()
        except FileNotFoundError:
            pass
        else:
            raise RuntimeError('Upgrade backup sibling exists; separate preservation is required')
    check_lock()
    result['openFilePidsBefore'] = holders()
    before = inventory(PROFILE)
    save('source-before.json', before)
    base = Path(tempfile.mkdtemp(prefix='baseline155-preserved-profile-', dir=CACHE))
    os.chmod(base, 0o700)
    dest = base / PROFILE.name
    result['preservedDirectory'] = str(dest)
    check_lock()
    copied = subprocess.run(['/usr/bin/ditto', str(PROFILE), str(dest)], capture_output=True, text=True)
    result['copyExitCode'] = copied.returncode
    if copied.returncode != 0:
        raise RuntimeError('ditto failed; partial copy retained at recorded destination')
    check_lock()
    after = inventory(PROFILE)
    preserved = inventory(dest)
    save('source-after.json', after)
    save('preserved.json', preserved)
    result['openFilePidsAfter'] = holders()
    check_lock()
    if before != after or before != preserved:
        raise RuntimeError('Source drift or copied entry/content/mode/xattr mismatch')
    result.update({'status': 'passed', 'entries': len(before['entries']), 'bytesIncludingXattrs': before['bytesIncludingXattrs'], 'originalApplicationLockHeldThroughout': True, 'sourceEntryBytesModesXattrsUnchanged': True, 'originalRootAndLockIdentityUnchanged': True, 'preservedEntryBytesModesXattrsMatch': True, 'upgradeBackupSiblingAbsentAtGuardChecks': True, 'sqliteConnectionOpened': False, 'rawFilesReadForHashing': True, 'keychainRead': False, 'restorePerformed': False, 'limits': ['The existing advisory lock excludes cooperating app openers only; it is not provider/mount/process settlement.', 'No production backup or rollback qualification. No key is copied; the profile name and original app master remain required.', 'No directory, lock inode, database or source file was replaced. The private cache copy is an additional retained artifact.', 'Manifest comparison covers entry set, bytes, modes and xattrs; timestamps, ACLs and complete metadata preservation or destination crash durability are not qualified.']})
except Exception as error:
    result['error'] = str(error)
finally:
    result['finishedAt'] = datetime.now(timezone.utc).isoformat()
    save('result.json', result)
    if lock is not None:
        os.close(lock)
print(json.dumps(result, indent=2))
raise SystemExit(0 if result['status'] == 'passed' else 1)
