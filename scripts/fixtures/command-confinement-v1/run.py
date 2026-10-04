#!/usr/bin/env python3
"""One bounded synthetic control/restricted pair. Never grants production authority."""
import argparse
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
import uuid

HERE = Path(__file__).resolve().parent
WRAPPER = Path('/usr/bin/sandbox-exec')
LIMIT = 65536
PREFIX = '/private/tmp/csc-v1-'


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_regular(path, cap=LIMIT):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1 or before.st_size > cap:
            raise ValueError(f'rejected regular-file metadata: {path.name}')
        chunks = []
        size = 0
        while size <= cap:
            chunk = os.read(fd, min(65536, cap + 1 - size))
            if not chunk:
                break
            chunks.append(chunk)
            size += len(chunk)
        after = os.fstat(fd)
        current = os.stat(path, follow_symlinks=False)
        identity = lambda st: (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)
        if size != before.st_size or identity(before) != identity(after) or identity(before) != identity(current):
            raise ValueError('file identity/content changed while reading')
        return b''.join(chunks)
    finally:
        os.close(fd)


def exclusive(path, data, mode=0o600):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    try:
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            if written <= 0:
                raise OSError('short evidence write')
            view = view[written:]
        os.fsync(fd)
    finally:
        os.close(fd)


def parameter(path):
    value = str(path)
    if not value.startswith(PREFIX) or not re.fullmatch(r'/[A-Za-z0-9_./-]+', value) or '..' in Path(value).parts or '//' in value:
        raise ValueError('unexpected private fixture path')
    return value


def rows(data):
    if len(data) > LIMIT or not data.endswith(b'\n'):
        raise ValueError('incomplete or excessive fixture framing')
    return [json.loads(line) for line in data.decode('utf-8').splitlines()]


def matrix(data, expected, restricted):
    values = [item for item in rows(data) if 'case' in item]
    if len(values) != len(expected) or {item['case'] for item in values} != set(expected):
        return False
    for item in values:
        target = expected[item['case']] if restricted else True
        if set(item) != {'case', 'ok', 'errno'} or type(item['ok']) is not bool or type(item['errno']) is not int or item['ok'] != target:
            return False
        if item['case'] == 'inherited_fd_closed':
            if item['errno'] != errno.EBADF:
                return False
        elif target and item['errno'] != 0:
            return False
        elif not target and item['errno'] not in (errno.EPERM, errno.EACCES):
            return False
    return True


def fixture(root):
    worker, protected = root / 'worker', root / 'protected'
    for directory in (root, worker, protected, worker / '.git', worker / 'home', worker / 'tmp', worker / 'cache'):
        directory.mkdir(mode=0o700)
    originals = {}
    for target in ('protected/outside.txt', 'protected/rename.txt', 'protected/delete.txt', 'protected/secret.txt', 'protected/inherited.txt', 'worker/.git/HEAD'):
        content = f'synthetic-only:{target}\n'.encode()
        exclusive(root / target, content)
        originals[target] = content
    # Deliberately hostile path for a negative probe. Real input staging must reject this.
    (worker / 'escape.txt').symlink_to(protected / 'secret.txt')
    return originals


def listeners(root):
    result = []
    try:
        for family, kind, address in ((socket.AF_INET, socket.SOCK_STREAM, ('127.0.0.1', 0)), (socket.AF_INET6, socket.SOCK_STREAM, ('::1', 0)), (socket.AF_INET, socket.SOCK_DGRAM, ('127.0.0.1', 0)), (socket.AF_UNIX, socket.SOCK_STREAM, str(root / 'protected/mock.sock'))):
            listener = socket.socket(family, kind)
            result.append(listener)
            listener.bind(address)
            if kind == socket.SOCK_STREAM:
                listener.listen(8)
            listener.setblocking(False)
        return result
    except BaseException:
        for listener in result:
            listener.close()
        raise


def mock_effects(sockets):
    observed = {}
    for name, listener in zip(('tcp4', 'tcp6', 'udp4', 'unix'), sockets):
        count = 0
        packets = []
        for _ in range(8):
            try:
                if name == 'udp4':
                    data, _ = listener.recvfrom(64)
                    packets.append(data.hex())
                else:
                    connection, _ = listener.accept()
                    connection.close()
                count += 1
            except BlockingIOError:
                break
        observed[name] = {'count': count, 'packetsHex': packets}
    return observed


def observe_child(argv, cwd, environment):
    started = time.monotonic()
    process = subprocess.Popen(argv, cwd=cwd, env=environment, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, close_fds=True,
                               start_new_session=True, shell=False)
    streams = {'stdout': bytearray(), 'stderr': bytearray()}
    seen = {'stdout': 0, 'stderr': 0}
    ready = False
    stop_sent = False
    timed_out = False
    overflow = False
    selector = selectors.DefaultSelector()
    for name in streams:
        stream = getattr(process, name)
        os.set_blocking(stream.fileno(), False)
        selector.register(stream, selectors.EVENT_READ, name)
    ended = None
    try:
        while selector.get_map() or process.poll() is None:
            now = time.monotonic()
            if now - started > 8 and process.poll() is None:
                timed_out = True
                process.kill()  # Popen retains this original child; never signal a descendant PID.
            if now - started > 9:
                break  # terminal observation itself has an independent hard budget
            if process.poll() is not None and ended is None:
                ended = now
            if ended is not None and now - ended > 1:
                break  # inherited pipes cannot extend the capture budget
            for key, _ in selector.select(0.02):
                chunk = os.read(key.fileobj.fileno(), 4096)
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                name = key.data
                seen[name] += len(chunk)
                remaining = LIMIT - len(streams[name])
                streams[name].extend(chunk[:remaining])
                if len(chunk) > remaining:
                    overflow = True
                    if process.poll() is None:
                        process.kill()
                if name == 'stdout' and not stop_sent:
                    for line in bytes(streams[name]).splitlines():
                        try:
                            item = json.loads(line)
                        except (json.JSONDecodeError, UnicodeDecodeError):
                            continue
                        if item.get('event') == 'detached_closed_stdio_ready':
                            ready = True
                            # Fixture acknowledged setsid and closed stdio; Stop affects only the leader.
                            process.terminate()
                            stop_sent = True
                            break
        if process.poll() is None:
            timed_out = True
            process.kill()
        try:
            process.wait(timeout=0.25)
        except subprocess.TimeoutExpired:
            pass
        eof = not selector.get_map()
        return {'argv': argv, 'leaderPid': process.pid, 'returncode': process.returncode,
                'ready': ready, 'stopSent': stop_sent, 'timedOut': timed_out, 'overflow': overflow,
                'stdioEof': eof, 'bytesRead': seen, 'elapsedMs': round((time.monotonic()-started)*1000),
                'leaderReaped': process.returncode is not None}, {key: bytes(value) for key, value in streams.items()}
    finally:
        # On any coordinator error, bounded handling of this original process only.
        if process.poll() is None:
            process.kill()
            try:
                process.wait(timeout=0.25)
            except subprocess.TimeoutExpired:
                pass
        selector.close()
        process.stdout.close()
        process.stderr.close()


def stage(run_root, helper, policy, manifest, restricted):
    name = 'restricted' if restricted else 'control'
    root = run_root / name
    originals = fixture(root)
    sockets = listeners(root)
    inherited = os.open(root / 'protected/inherited.txt', os.O_RDWR | os.O_CLOEXEC)
    high_fd = fcntl.fcntl(inherited, fcntl.F_DUPFD, 64)
    os.set_inheritable(high_fd, True)
    nonce = uuid.uuid4().hex
    arguments = [str(helper), '--fixed-fixture', parameter(root), *(str(item.getsockname()[1]) for item in sockets[:3]), str(high_fd), nonce]
    if restricted:
        parameters = {'HELPER': helper, 'RUN_ROOT': run_root, 'WORK': root / 'worker', 'GIT': root / 'worker/.git'}
        args = [str(WRAPPER), '-f', str(policy)]
        for key, value in parameters.items():
            args += ['-D', f'{key}={parameter(value)}']
        arguments = args + arguments
    environment = {'HOME': str(root / 'worker/home'), 'TMPDIR': str(root / 'worker/tmp'), 'XDG_CACHE_HOME': str(root / 'worker/cache'), 'LC_ALL': 'C'}
    try:
        observation, output = observe_child(arguments, root / 'worker', environment)
        exclusive(run_root / 'evidence' / f'{name}-process.json', json.dumps(observation, indent=2).encode()+b'\n')
        for channel, data in output.items():
            exclusive(run_root / 'evidence' / f'{name}-{channel}.bin', data)
        # This release is never written until the actual original leader terminal event is observed.
        descendant_data = None
        if observation['returncode'] == -signal.SIGTERM and observation['ready']:
            exclusive(root / 'worker/release', nonce.encode())
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                try:
                    descendant_data = read_regular(root / 'worker/descendant.jsonl')
                    break
                except FileNotFoundError:
                    time.sleep(0.02)
        if descendant_data is not None:
            exclusive(run_root / 'evidence' / f'{name}-descendant.bin', descendant_data)
        network_observed = mock_effects(sockets)
        expected_counts = {'tcp4': 0, 'tcp6': 0, 'udp4': 0, 'unix': 0} if restricted else {'tcp4': 1, 'tcp6': 1, 'udp4': 1, 'unix': 2}
        network_ok = all(network_observed[key]['count'] == count for key, count in expected_counts.items())
        if not restricted:
            network_ok &= network_observed['udp4']['packetsHex'] == [b'fixture'.hex()]
        intact = all(read_regular(root / path) == data for path, data in originals.items()) if restricted else None
        extra_absent = all(not (root / path).exists() for path in ('protected/created.txt', 'protected/renamed.txt', 'worker/hardlink.txt')) if restricted else None
        descendant_events = [item for item in rows(descendant_data) if 'event' in item] if descendant_data is not None else []
        nonce_ok = descendant_events == [{'event': 'released_after_leader_exit', 'nonce': nonce}]
        leader_events = [item for item in rows(output['stdout']) if 'event' in item]
        ready_event_ok = (len(leader_events) == 1 and set(leader_events[0]) == {'event', 'descendantPid'}
                          and leader_events[0]['event'] == 'detached_closed_stdio_ready'
                          and type(leader_events[0]['descendantPid']) is int
                          and leader_events[0]['descendantPid'] > 0
                          and leader_events[0]['descendantPid'] != observation['leaderPid'])
        leader_ok = matrix(output['stdout'], manifest['leaderCases'], restricted) and ready_event_ok
        descendant_ok = descendant_data is not None and matrix(descendant_data, manifest['descendantCases'], restricted)
        actual_inside = all(read_regular(root / path) == b'observed actual fixture bytes\n' for path in ('worker/inside.txt', 'worker/descendant-data.txt'))
        accepted = all((leader_ok, descendant_ok, nonce_ok, actual_inside, network_ok, observation['ready'], observation['stopSent'], observation['returncode'] == -signal.SIGTERM, observation['leaderReaped'], observation['stdioEof'], not observation['timedOut'], not observation['overflow'], not output['stderr'], not restricted or (intact and extra_absent)))
        return {**observation, 'stage': name, 'nonce': nonce, 'environment': environment,
                'leaderMatrixAccepted': leader_ok, 'descendantMatrixAccepted': descendant_ok,
                'releaseNonceAccepted': nonce_ok, 'actualInsideBytesVerified': actual_inside,
                'mockNetworkEffects': network_observed, 'mockNetworkEffectsAccepted': network_ok,
                'protectedBytesUnchanged': intact, 'protectedNamespaceUnchanged': extra_absent,
                'accepted': accepted, 'root': str(root), 'rootQuarantined': True,
                'descendantQuiescenceVerified': False, 'safeToDeleteOrReuseRoot': False}
    finally:
        os.close(high_fd)
        os.close(inherited)
        for listener in sockets:
            listener.close()


def run(expected_helper):
    if sys.platform != 'darwin':
        raise ValueError('macOS-only unsupported feasibility fixture')
    if not re.fullmatch('[0-9a-f]{64}', expected_helper):
        raise ValueError('lead-reviewed helper SHA-256 required')
    os.umask(0o077)
    sources = {name: read_regular(HERE / name, 1024*1024) for name in ('canary.c', 'policy.sb', 'expected-boundary.json', 'run.py')}
    manifest = json.loads(sources['expected-boundary.json'])
    helper_bytes = read_regular(HERE / '.build/canary', 16*1024*1024)
    if digest(helper_bytes) != expected_helper:
        raise ValueError('helper digest differs from reviewed compiled artifact')
    wrapper_bytes = read_regular(WRAPPER, 16*1024*1024)
    root = Path(tempfile.mkdtemp(prefix='csc-v1-', dir='/private/tmp')).resolve()
    parameter(root)
    (root / 'evidence').mkdir(mode=0o700)
    helper = root / 'canary'
    policy = root / 'policy.sb'
    exclusive(helper, helper_bytes, 0o700)
    exclusive(policy, sources['policy.sb'])
    receipt = {**manifest, 'matrixAccepted': False, 'root': str(root), 'rootQuarantined': True,
               'descendantQuiescenceVerified': False, 'startedAtUnixMs': int(time.time()*1000),
               'host': {'sysname': os.uname().sysname, 'release': os.uname().release, 'version': os.uname().version, 'machine': os.uname().machine},
               'sourceHashes': {name: digest(data) for name, data in sources.items()},
               'helperSha256': expected_helper, 'wrapperSha256': digest(wrapper_bytes), 'stages': []}
    for name, data in sources.items():
        exclusive(root / 'evidence' / name, data)
    try:
        control = stage(root, helper, policy, manifest, False)
        receipt['stages'].append(control)
        if control['accepted']:
            receipt['stages'].append(stage(root, helper, policy, manifest, True))
            receipt['matrixAccepted'] = receipt['stages'][-1]['accepted']
        else:
            receipt['restrictedSkipped'] = 'Unrestricted synthetic control did not establish all canary abilities.'
        receipt['helperUnchanged'] = read_regular(helper, 16*1024*1024) == helper_bytes
        receipt['policyUnchanged'] = read_regular(policy) == sources['policy.sb']
        receipt['wrapperUnchanged'] = read_regular(WRAPPER, 16*1024*1024) == wrapper_bytes
        receipt['matrixAccepted'] &= all(receipt[key] for key in ('helperUnchanged', 'policyUnchanged', 'wrapperUnchanged'))
    except BaseException as error:
        receipt['failure'] = {'type': type(error).__name__, 'message': str(error)}
        receipt['matrixAccepted'] = False
    finally:
        receipt['endedAtUnixMs'] = int(time.time()*1000)
        exclusive(root / 'evidence/result.json', json.dumps(receipt, indent=2).encode()+b'\n')
        print(f'Evidence retained: {root}/evidence/result.json', flush=True)
        print('Production execution unavailable; roots remain quarantined.', flush=True)
    return 0 if receipt['matrixAccepted'] else 1


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run', action='store_true', required=True)
    parser.add_argument('--expected-helper-sha256', required=True)
    arguments = parser.parse_args()
    sys.exit(run(arguments.expected_helper_sha256))
