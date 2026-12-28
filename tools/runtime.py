"""Process-level limits, PTY exit and a paused client. Requires a disposable display."""
import argparse
import json
import os
from pathlib import Path
import resource
import signal
import subprocess as sp
import sys
import tempfile
import time
import tty
import select


def child(root):
    tty.setraw(0)
    os.write(1, b"\x1b[?25l")
    for i in range(2):
        os.write(1, b'\x1b[3;4H\x1b[6n')
        reply = b''
        while select.select([0], [], [], 2)[0]:
            reply += os.read(0, 256)
            if b'\x1b[3;4R' in reply:
                break
        if b'\x1b[3;4R' not in reply:
            sys.exit(10)
        (root / str(i)).touch()
        if not i:
            while not (root / 'resume').exists():
                time.sleep(.02)
    sys.exit(23)


def limits():
    for key, cap in [(resource.RLIMIT_AS, 48 << 20), (resource.RLIMIT_NOFILE, 32)]:
        resource.setrlimit(key, (cap, cap))


def check(binary):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        env = dict(os.environ, TROUT_DIAGNOSTICS='json', XDG_CONFIG_HOME=directory)
        for args, display in [(['--', '/bin/true'], str(root/'absent')),
                              (['--', str(root/'missing')], os.environ['WAYLAND_DISPLAY'])]:
            p = sp.run([binary, *args], env=dict(env, WAYLAND_DISPLAY=display),
                       capture_output=True, timeout=8)
            if p.returncode != 1 or json.loads(p.stderr.splitlines()[-1])['event'] != 'fatal':
                raise RuntimeError(p.stderr)
        with sp.Popen([binary, '--', sys.executable, str(Path(__file__).resolve()),
                       '--child', directory], env=env, preexec_fn=limits) as proc:
            try:
                for _ in range(250):
                    if (root/'0').exists():
                        break
                    if proc.poll() is not None:
                        raise RuntimeError('early exit')
                    time.sleep(.02)
                else:
                    raise RuntimeError('initial cursor reply timed out')
                from soak import sample
                time.sleep(.35)
                initial = sample(proc.pid)
                time.sleep(1)
                idle = sample(proc.pid)
                before = initial['fds']
                proc.send_signal(signal.SIGSTOP)
                if not os.WIFSTOPPED(os.waitpid(proc.pid, os.WUNTRACED)[1]):
                    raise RuntimeError('pause failed')
                (root/'resume').touch()
                time.sleep(.25)
                proc.send_signal(signal.SIGCONT)
                status = proc.wait(timeout=8)
                if status != 23 or not (root/'1').exists():
                    raise RuntimeError(f'PTY did not recover or preserve child status: {status}')
                print(json.dumps(dict(result='pass', initial_fds=before, limit_mib=48,
                                      fd_limit=32, pause_ms=250, exit_code=status,
                                      idle_pss_kib=idle['Pss'],
                                      idle_cpu_s=idle['cpu_s']-initial['cpu_s'])))
            finally:
                if proc.poll() is None:
                    proc.kill()


if __name__ == '__main__':
    ap = argparse.ArgumentParser()
    ap.add_argument('--binary', default='target/product/trout')
    ap.add_argument('--child', type=Path)
    args = ap.parse_args()
    if args.child:
        child(args.child)
    else:
        check(args.binary)
