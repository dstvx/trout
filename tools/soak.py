#!/usr/bin/env python3
"""Repeat a deterministic mixed terminal workload. Sample the terminal, excluding the child."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def workload(seconds, ready):
    end = time.monotonic() + seconds
    line = 0
    while time.monotonic() < end:
        for _ in range(64):
            print(f'\033[38;5;{line % 256}m{line:08d}  界 café π  {line * 2654435761 % 2**32:08x}\033[m')
            line += 1
        print('\033_Ga=T,f=24,s=1,v=1,c=12,r=4,C=1,q=2;/wAA\033\\', end='', flush=True)
        time.sleep(.025)
        print('\033[2J\033[3J\033[H', end='', flush=True)
        time.sleep(.075)
    Path(ready).write_text(str(line))
    time.sleep(2)


def sample(pid):
    root = Path(f'/proc/{pid}')
    m = {s.split(':')[0]: int(s.split()[1]) for s in (root/'smaps_rollup').read_text().splitlines()
         if s.startswith(('Pss:', 'Rss:'))}
    m['fds'] = len(list((root/'fd').iterdir()))
    m['cpu_s'] = sum(map(int, (root/'stat').read_text().rsplit(')', 1)[1].split()[11:13])) / os.sysconf('SC_CLK_TCK')
    for path in Path('/sys/class/drm/card0/device/hwmon').glob('*/power1_average'):
        try:
            m['gpu_board_w'] = int(path.read_text()) / 1e6
        except (OSError, ValueError):
            pass
    return m


if __name__ == '__main__':
    import tempfile
    ap = argparse.ArgumentParser()
    ap.add_argument('--seconds', type=int, default=600)
    ap.add_argument('--binary', default='target/product/trout')
    ap.add_argument('--child')
    ap.add_argument('--growth-kib', type=int, default=2048)
    ap.add_argument('--renderer', choices=['composite','shm'], default='composite')
    args = ap.parse_args()
    if args.child:
        workload(args.seconds, args.child)
        sys.exit()
    with tempfile.TemporaryDirectory() as tmp:
        ready = Path(tmp)/'done'
        proc = subprocess.Popen([args.binary, '--renderer', args.renderer, '--', sys.executable, str(Path(__file__).resolve()),
                                 '--child', str(ready), '--seconds', str(args.seconds)])
        start = time.monotonic()
        import collections
        samples = collections.deque(maxlen=10)
        baseline = []
        count = 0
        try:
            while proc.poll() is None:
                time.sleep(1)
                if proc.poll() is not None:
                    break
                try:
                    row = sample(proc.pid)
                except (FileNotFoundError, ProcessLookupError):
                    if proc.poll() is None:
                        raise
                    break
                row['elapsed'] = round(time.monotonic()-start, 2)
                print(json.dumps(row), flush=True)
                if not {'Pss', 'Rss'} <= row.keys():
                    break
                count += 1
                if 11 <= count <= 20:
                    baseline.append(row)
                samples.append(row)
                if row['elapsed'] > args.seconds + 15:
                    raise SystemExit('terminal timed out')
            if proc.wait(timeout=3) or count < args.seconds * .95 or not ready.exists() or not samples:
                raise SystemExit('incomplete workload')
            if count >= 30:
                from statistics import median
                def growth(key):
                    return median(x[key] for x in samples) - median(x[key] for x in baseline)
                if growth('fds') > 2:
                    raise SystemExit('descriptor growth exceeds budget')
                if growth('Pss') > args.growth_kib:
                    raise SystemExit('PSS growth exceeds budget')
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
