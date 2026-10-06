#!/usr/bin/env python3
"""Read-only audit of one finalized, unchanged mixed_project_performance run.

Usage: audit_mixed_project_performance.py RUNROOT --run-receipt FINAL_JSON
FINAL_JSON must contain integer exitCode and finishedAt (or completedAt).
Writes only JSON to stdout. Exit 0: verified pass; 1: recorded benchmark failure;
2: missing/incomplete/inconsistent evidence. Never opens the fixture database.
"""
import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import sys

EXPECTED = {
    'reopenedStoreNativeProjectReadModelAndSerialization': 2_000_000_000,
    'warmNativeProjectReadModelAndSerialization': 2_000_000_000,
    'nativeActivityStorageSearch_broad': 300_000_000,
    'nativeActivityStorageSearch_ties': 300_000_000,
    'nativeActivityStorageSearch_archivedRare': 300_000_000,
    'nativeActivityStorageSearch_absent': 300_000_000,
    'nativeGitDiscoverOpenFirst100AndSerialization': 2_000_000_000,
}
EMBEDDED = {
    'Cargo.lock', 'crates/orchestrator/examples/mixed_project_performance.rs',
    'crates/orchestrator/src/project_activity.rs', 'crates/orchestrator/src/projects.rs',
    'crates/orchestrator/src/direct_chat.rs', 'crates/orchestrator/src/service.rs',
    'crates/orchestrator/src/execution.rs', 'crates/storage/src/lib.rs',
    'crates/workspace/src/source_control.rs', 'crates/workspace/src/source_control_history.rs',
    'crates/workspace/src/source_control_process.rs',
}
HARNESS = 'crates/orchestrator/examples/mixed_project_performance.rs'
HARNESS_HASH = 'b63da1dd1ed1f3f63593c3d7ffb66fdb5e7686bfb501072058fc3dc189410412'
GIB = 1024 ** 3
SHA = re.compile(r'[0-9a-f]{64}\Z')


def integer(value):
    return type(value) is int


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate JSON key: ' + key)
        result[key] = value
    return result


def decode(text):
    return json.loads(text, object_pairs_hook=unique_object,
                      parse_constant=lambda value: (_ for _ in ()).throw(ValueError('nonfinite JSON: ' + value)))


def read_json(path):
    if path.stat().st_size > 4 * 1024 * 1024:
        raise ValueError('metadata exceeds audit bound: ' + str(path))
    value = decode(path.read_text(encoding='utf-8'))
    if not isinstance(value, dict):
        raise ValueError('expected JSON object: ' + str(path))
    return value


def timestamp(value):
    if not isinstance(value, str):
        raise ValueError('missing finalized timestamp')
    value = dt.datetime.fromisoformat(value.replace('Z', '+00:00'))
    if value.tzinfo is None:
        raise ValueError('timestamp lacks timezone')
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('runroot', type=Path)
    parser.add_argument('--run-receipt', type=Path, required=True)
    args = parser.parse_args()
    root = args.runroot.resolve()
    issues, metrics, hashes = [], [], {}

    def check(condition, message):
        if not condition:
            issues.append(message)

    result = {
        'schemaVersion': 1, 'runRoot': str(root), 'auditedAt': dt.datetime.now(dt.timezone.utc).isoformat(),
        'readOnly': True, 'benchmarkPassed': False, 'evidenceConsistent': False,
        'issues': issues, 'recomputedMetrics': metrics, 'artifactSha256': hashes,
        'limitations': [
            'Recorded exact-result flags are checked; this audit does not query the encrypted database or independently reconstruct result bytes/BM25 rankings.',
            'Embedded hashes cover selected compile-time files, not all build inputs or compiler flags.',
            'Results are debug native backend observations, not installed UI, provider, ordinary-chat search, checkpoint, cold-cache or merge-heavy Git qualification.',
            'September 30 used external-backed APFS; an internal-APFS rerun is not an isolated receipt-optimization comparison.',
        ],
    }
    try:
        # Require explicit outer completion before opening any partial benchmark results.
        end = read_json(args.run_receipt)
        end_time = timestamp(end.get('finishedAt', end.get('completedAt')))
        if not integer(end.get('exitCode')):
            raise ValueError('final outer receipt needs integer exitCode')
        result['outerExitCode'] = end['exitCode']
        result['finalizedAt'] = end_time.isoformat()
        hashes[str(args.run_receipt.resolve())] = digest(args.run_receipt)
        pre = read_json(root / 'preflight.json')
        build = read_json(root / 'build.json')
        start = read_json(root / 'run-start.json')
        check(timestamp(start.get('startedAt')) <= end_time, 'run completion precedes start')
        check(timestamp(build.get('startedAt')) <= timestamp(build.get('finishedAt')) <= timestamp(start.get('startedAt')),
              'build/run timestamp order is inconsistent')
        check(build.get('exitCode') == 0, 'build did not succeed')
        check(build.get('sourceHashesUnchanged') is True, 'build source-stability receipt is missing/false')
        check(start.get('fixtureCodeChanged') is False and start.get('boundsChanged') is False
              and start.get('outputsFresh') is True, 'outer unchanged/fresh workload receipts are not confirmed')
        check(start.get('buildMode') == 'debug', 'expected debug comparison build')
        check(start.get('sourceCommit') == pre.get('commit'), 'outer source commits disagree')
        check(build.get('command') == ['node', 'scripts/native.mjs', 'cargo', 'build', '--locked',
                                      '-p', 'codeswitch-orchestrator', '--example', 'mixed_project_performance'],
              'build command differs from approved unchanged debug target')
        check(integer(pre.get('availableBytes')) and pre['availableBytes'] >= 12 * GIB,
              'preflight does not prove unchanged 12 GiB start minimum')
        check(pre.get('minimumRequiredBytes') == 12 * GIB, 'preflight minimum changed')
        expected_workload = {'events': 10000, 'runs': 20, 'commits': 120, 'warmups': 5,
                             'samplesPerMetric': 100, 'setupSeconds': 2700, 'totalSeconds': 3600,
                             'maximumDatabaseBytes': 10 * GIB, 'minimumRemainingBytes': 2 * GIB}
        check(pre.get('workload') == expected_workload, 'outer workload/bounds changed')
        fixture = root / 'fixture'
        check(Path(pre.get('outputPath', '')).resolve() == fixture, 'outer output path is not this fixture')
        command = start.get('command')
        if not (isinstance(command, list) and len(command) == 5
                and command[:2] == ['/usr/bin/time', '-l'] and command[3] == '--output'):
            raise ValueError('outer run command must identify time -l, binary and exact output')
        binary = Path(command[2])
        check(Path(command[4]).resolve() == fixture, 'run command output disagrees with preflight')
        actual_binary = digest(binary)
        check(start.get('binarySha256') == actual_binary, 'binary on disk differs from start receipt')
        check(end.get('binarySha256After') == actual_binary, 'final binarySha256After is missing or disagrees')
        if 'binarySha256' in end:
            check(end['binarySha256'] == actual_binary, 'final binary digest disagrees')
        result['binarySha256'] = actual_binary
        provenance = read_json(fixture / 'provenance.json')
        check(provenance.get('executableSha256') == actual_binary, 'executed provenance/binary digest differs')
        check(provenance.get('debugAssertions') is True, 'embedded provenance is not debug')
        check(provenance.get('architecture') == 'aarch64' and provenance.get('os') == 'macos',
              'embedded platform is not expected Apple Silicon macOS')
        embedded, captured = provenance.get('embeddedSelectedSourceSha256'), pre.get('sourceHashes')
        if not isinstance(embedded, dict) or not isinstance(captured, dict):
            raise ValueError('missing source-hash maps')
        check(end.get('sourceHashesUnchanged') is True, 'final source-stability receipt is missing/false')
        check(end.get('sourceHashesAfter') == captured, 'final source-hash map is missing or differs from preflight')
        check(set(embedded) == EMBEDDED, 'embedded selected-file set differs')
        check(embedded.get(HARNESS) == HARNESS_HASH, 'benchmark harness is not byte-identical to original')
        source_root = Path(pre.get('root', ''))
        source_mismatches = []
        for name, saved in captured.items():
            if not isinstance(saved, str) or not SHA.fullmatch(saved):
                issues.append('invalid preflight source digest: ' + name)
                continue
            if Path(name).is_absolute() or '..' in Path(name).parts:
                raise ValueError('unexpected source path: ' + name)
            if digest(source_root / name) != saved:
                source_mismatches.append(name)
        check(not source_mismatches, 'current selected source differs from frozen preflight: ' + ', '.join(source_mismatches))
        check(all(isinstance(value, str) and SHA.fullmatch(value) and captured.get(name) == value
                  for name, value in embedded.items()), 'embedded sources differ from outer source hashes')
        result['sourceCommit'] = pre.get('commit')
        result['embeddedSourcesMatchOuterReceipt'] = all(captured.get(k) == v for k, v in embedded.items())
        check(build.get('logSha256') == digest(root / 'build.log'), 'build log hash differs from receipt')
        for name in ['preflight.json', 'build.json', 'run-start.json', 'build.log', 'run.stdout.log',
                     'run.stderr.log', 'compiler.stdout.log', 'node.stdout.log', 'os.stdout.log', 'git.stdout.log',
                     'fixture/provenance.json']:
            path = root / name
            hashes[name] = digest(path)
        for field, name in [('stdoutSha256', 'run.stdout.log'), ('stderrSha256', 'run.stderr.log'),
                            ('stdoutLogSha256', 'run.stdout.log'), ('stderrLogSha256', 'run.stderr.log')]:
            if field in end:
                check(end[field] == hashes[name], 'final outer log digest disagrees: ' + field)
        final_files = end.get('files')
        if not isinstance(final_files, dict):
            raise ValueError('final receipt needs a relative-path SHA map in files')
        audited_final_files, ignored_final_files = [], []
        for name, saved in final_files.items():
            relative = Path(name)
            if relative.is_absolute() or '..' in relative.parts or not name or relative == Path('.'):
                raise ValueError('unexpected final recorded file path: ' + name)
            if not isinstance(saved, str) or not SHA.fullmatch(saved):
                raise ValueError('invalid final recorded file digest: ' + name)
            # Audit captured metadata, logs and samples only, never encrypted database/WAL/blob files.
            if relative.suffix not in {'.json', '.jsonl', '.log'}:
                ignored_final_files.append(name)
                continue
            path = root / relative
            if not path.resolve().is_relative_to(root):
                raise ValueError('recorded evidence path escapes run root: ' + name)
            actual = digest(path)
            hashes[name] = actual
            check(actual == saved, 'final recorded file digest differs: ' + name)
            audited_final_files.append(name)
        result['finalRecordedFilesAudited'] = audited_final_files
        result['finalRecordedFilesNotOpened'] = ignored_final_files
        stderr = (root / 'run.stderr.log').read_text(encoding='utf-8')
        rss = re.search(r'^\s*(\d+)\s+maximum resident set size\s*$', stderr, re.M)
        check(rss is not None, 'time -l maximum resident set size is absent')
        result['maximumResidentSetSizeRaw'] = int(rss.group(1)) if rss else None
        result['maximumResidentSetSizeUnit'] = 'Darwin time -l raw reported value; preserved in run.stderr.log'

        report_path, failure_path = fixture / 'report.json', fixture / 'failure.json'
        report = read_json(report_path) if report_path.exists() else None
        failure = read_json(failure_path) if failure_path.exists() else None
        check(not (report is not None and failure is not None), 'both report and failure exist')
        if report is None and failure is None:
            issues.append('final report/failure is absent; interrupted or incomplete run cannot pass')
        samples_path = fixture / 'samples.jsonl'
        if samples_path.stat().st_size > 32 * 1024 * 1024:
            raise ValueError('samples exceed audit bound')
        raw = samples_path.read_text(encoding='utf-8')
        check(not raw or raw.endswith('\n'), 'sample stream has an incomplete final line')
        lines = raw.splitlines()
        check(len(lines) <= 735, 'more than unchanged 735 total samples')
        groups = {name: [] for name in EXPECTED}
        previous_order, next_index = 0, 0
        names = list(EXPECTED)
        for line_number, line in enumerate(lines, 1):
            sample = decode(line)
            if not isinstance(sample, dict) or sample.get('metric') not in EXPECTED:
                raise ValueError('unknown sample metric at line ' + str(line_number))
            name, index = sample['metric'], sample.get('index')
            order = names.index(name)
            if order != previous_order:
                check(order == previous_order + 1 and next_index == 105, 'sample metric order/prefix is invalid')
                previous_order, next_index = order, 0
            check(integer(index) and index == next_index and 0 <= index < 105, 'sample index/gap/duplicate at line ' + str(line_number))
            next_index += 1
            check(type(sample.get('warmup')) is bool and sample['warmup'] == (index < 5),
                  'warmup identity mismatch at line ' + str(line_number))
            if 'error' not in sample:
                check(integer(sample.get('durationNs')) and sample['durationNs'] >= 0, 'invalid duration at line ' + str(line_number))
                check(integer(sample.get('serializedBytes')) and sample['serializedBytes'] >= 0, 'invalid byte count at line ' + str(line_number))
                check(type(sample.get('exactResultMatches')) is bool, 'missing exact-result observation at line ' + str(line_number))
            groups[name].append(sample)
        hashes['fixture/samples.jsonl'] = digest(samples_path)
        result['totalSampleRows'] = len(lines)
        result['successfulExactMatchRows'] = sum(s.get('exactResultMatches') is True for values in groups.values() for s in values)
        supplied_metrics = report.get('metrics', []) if report else failure.get('completedMetrics', []) if failure else []
        if not isinstance(supplied_metrics, list):
            raise ValueError('metrics must be an array')
        supplied_names = [m.get('name') for m in supplied_metrics if isinstance(m, dict)]
        check(len(supplied_names) == len(supplied_metrics) and supplied_names == names[:len(supplied_names)],
              'reported metric identities/order are invalid')
        flags = []
        for metric in supplied_metrics:
            if not isinstance(metric, dict) or metric.get('name') not in EXPECTED:
                raise ValueError('unexpected reported metric')
            name = metric['name']
            samples = groups[name]
            check(len(samples) == 105, name + ': completed metric lacks 105 rows')
            valid = all('error' not in s and s.get('exactResultMatches') is True and integer(s.get('durationNs'))
                        and s['durationNs'] >= 0 for s in samples)
            check(valid, name + ': completed metric contains missing/failed/nonmatching samples')
            durations = [s['durationNs'] for s in samples if s.get('warmup') is False and integer(s.get('durationNs'))]
            if not valid or len(durations) != 100:
                check(False, name + ': expected exactly 100 measured durations')
                continue
            p95 = sorted(durations)[94]
            below = p95 < EXPECTED[name]
            flags.append(below)
            check(metric.get('samplesNs') == durations, name + ': reported raw durations differ')
            check(metric.get('p95Ns') == p95, name + ': p95 does not match raw samples')
            check(metric.get('thresholdNs') == EXPECTED[name], name + ': threshold changed')
            check(metric.get('strictlyBelowThreshold') is below, name + ': threshold flag differs')
            check(all(s.get('serializedBytes') == metric.get('serializedBytes') for s in samples), name + ': serialized size drift')
            check(isinstance(metric.get('resultSha256'), str) and SHA.fullmatch(metric['resultSha256']), name + ': result hash malformed')
            metrics.append({'name': name, 'warmups': sum(s.get('warmup') is True for s in samples),
                            'measuredSamples': len(durations), 'p95Ns': p95,
                            'thresholdNs': EXPECTED[name], 'strictlyBelowThreshold': below})
        if report is not None:
            hashes['fixture/report.json'] = digest(report_path)
            check(len(lines) == 735 and supplied_names == names, 'complete report lacks all seven full metrics/735 rows')
            check(all(s.get('exactResultMatches') is True for values in groups.values() for s in values), 'report contains a failed exact-result observation')
            all_below = len(flags) == 7 and all(flags)
            check(report.get('schemaVersion') == 1, 'report schema changed')
            check(report.get('warmupsPerMetric') == 5 and report.get('measuredSamplesPerMetric') == 100, 'sample plan changed')
            check(report.get('percentile') == 'nearest rank sorted[ceil(0.95*N)-1]', 'percentile definition changed')
            check(report.get('thresholdsMet') is all_below, 'overall threshold flag differs')
            check(report.get('status') == ('complete' if all_below else 'thresholdExceeded'), 'overall report status differs')
            check(end['exitCode'] == (0 if all_below else 1), 'outer exit disagrees with report result')
            expected_fixture = {'nativeActivityEvents': 10000, 'nativeBookkeepingRuns': 20,
                                'liveWindow': 512, 'archivedEvents': 9488, 'retainedCheckpointEvents': 341,
                                'shadowProjectEvents': 32, 'realGitCommits': 120,
                                'gitTopology': 'linear with branch and tag decorations'}
            fixture_info = report.get('fixture', {})
            check(isinstance(fixture_info, dict) and all(fixture_info.get(k) == v for k, v in expected_fixture.items()), 'fixture counts/topology changed')
            check(fixture_info.get('activityKinds') == {'Progress': 6620, 'Started': 20, 'Intention': 2000,
                  'FilesChanged': 1000, 'CheckResult': 180, 'Decision': 80, 'Blocker': 80, 'Result': 20}, 'activity mix differs')
            git_ids = fixture_info.get('gitObjectIds', [])
            check(isinstance(git_ids, list) and len(git_ids) == 120 and len(set(git_ids)) == 120, 'Git identities are incomplete/duplicate')
            check(integer(fixture_info.get('databaseBytes')) and 0 <= fixture_info['databaseBytes'] < 10 * GIB, 'database footprint exceeds unchanged ceiling')
            check(report.get('measuredStateUnchanged') is True, 'measured state changed or is unverified')
            check(isinstance(report.get('measuredStateFingerprint'), str) and SHA.fullmatch(report['measuredStateFingerprint']), 'state fingerprint malformed')
            queries = report.get('search', [])
            expected_search = [('broad', 'nativefixture', 9960), ('ties', 'rankprobe', 100),
                               ('archivedRare', 'rarecanaryomega', 1), ('absent', 'neverstoredcanaryterm', 0)]
            check(isinstance(queries, list) and len(queries) == 4, 'search cases differ')
            for i, (name, query, count) in enumerate(expected_search):
                item = queries[i] if isinstance(queries, list) and i < len(queries) else {}
                check(isinstance(item, dict) and item.get('name') == name and item.get('query') == query
                      and item.get('matchingOriginalEvents') == count and item.get('returnedEvents') == min(100, count), 'search cardinality differs: ' + name)
                ids = item.get('eventIds', [])
                check(isinstance(ids, list) and len(ids) == min(100, count) and len(set(ids)) == len(ids), 'search identities differ: ' + name)
            expected_bounds = {'setupSeconds': 2700, 'totalSeconds': 3600, 'maxDatabaseBytes': 10 * GIB,
                               'minimumStartFreeBytes': 12 * GIB, 'minimumRemainingFreeBytes': 2 * GIB}
            bounds = report.get('bounds', {})
            check(isinstance(bounds, dict) and all(bounds.get(k) == v for k, v in expected_bounds.items()), 'report limits changed')
            limits = report.get('limitations', {})
            for key in ['savedChatSearchMeasured', 'nativeCheckpointAssemblyMeasured', 'desktopProjectOpenGateProven',
                        'desktopSearchGateProven', 'desktopGitGraphGateProven', 'mergeHeavyGitMeasured', 'coldCacheMeasured']:
                check(isinstance(limits, dict) and limits.get(key) is False, 'unsupported qualification claim: ' + key)
            result['unsupportedQualificationFlags'] = {key: limits.get(key) for key in [
                'savedChatSearchMeasured', 'nativeCheckpointAssemblyMeasured', 'desktopProjectOpenGateProven',
                'desktopSearchGateProven', 'desktopGitGraphGateProven', 'mergeHeavyGitMeasured', 'coldCacheMeasured']}
            result['reportedStatus'] = report.get('status')
            result['setupNsIncludingValidation'] = report.get('seedNsIncludingValidation')
            result['totalNs'] = report.get('totalNs')
            result['benchmarkPassed'] = all_below and end['exitCode'] == 0 and not issues
        elif failure is not None:
            hashes['fixture/failure.json'] = digest(failure_path)
            check(failure.get('status') == 'failed' and end['exitCode'] != 0, 'failure status/exit is contradictory')
            check(failure.get('desktopGatesProven') is False, 'failure cannot prove desktop gates')
            seeded = failure.get('seededNativeActivityEvents')
            check(integer(seeded) and 0 <= seeded <= 10000, 'invalid partial seeded count')
            check(integer(failure.get('elapsedNs')) and failure['elapsedNs'] >= 0, 'invalid failed-run elapsed time')
            phase = failure.get('phase')
            check(phase == 'setup' or phase in EXPECTED, 'unknown failure phase')
            if phase == 'setup':
                check(not lines and not supplied_metrics, 'setup failure claims completed metric samples')
            result['reportedStatus'] = 'failed'
            result['failurePhase'] = phase
            result['failureReason'] = failure.get('error')
            result['seededNativeActivityEvents'] = seeded
        result['evidenceConsistent'] = not issues
        result['status'] = 'passed' if result['benchmarkPassed'] else 'invalidEvidence' if issues else 'benchmarkFailed'
        print(json.dumps(result, indent=2))
        return 0 if result['benchmarkPassed'] else 2 if issues else 1
    except (OSError, ValueError, TypeError, KeyError, IndexError) as error:
        issues.append(str(error))
        result['status'] = 'incompleteOrInvalidEvidence'
        print(json.dumps(result, indent=2))
        return 2


if __name__ == '__main__':
    sys.exit(main())
