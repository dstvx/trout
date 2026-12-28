"""Validate the staged ncurses entry and its actual parameter expansions."""
import os
from pathlib import Path
import subprocess
import sys

root = Path(sys.argv[1]).resolve()
if not any(root.glob('*/trout')):
    sys.exit('missing staged terminfo entry')
env = dict(os.environ, TERMINFO=str(root), TERM='trout', TERMINFO_DIRS=str(root))
cases = {
    ('colors',): b'256\n', ('cup', 3, 8): b'\033[4;9H',
    ('csr', 1, 5): b'\033[2;6r', ('hpa', 5): b'\033[6G',
    ('vpa', 4): b'\033[5d', ('cuf', 3): b'\033[3C',
    ('ich', 4): b'\033[4@', ('dch', 4): b'\033[4P',
    ('smcup',): b'\033[?1049h', ('rmcup',): b'\033[?1049l',
    ('setaf', 123): b'\033[38;5;123m', ('setab', 8): b'\033[48;5;8m',
    ('smkx',): b'\033[?1h', ('rmkx',): b'\033[?1l',
    ('kcuu1',): b'\033OA', ('kcud1',): b'\033OB',
    ('kcuf1',): b'\033OC', ('kcub1',): b'\033OD',
    ('BE',): b'\033[?2004h', ('BD',): b'\033[?2004l',
    ('focus', 1): b'\033[?1004h', ('focus', 0): b'\033[?1004l',
    ('Smulx', 3): b'\033[4:3m', ('Ss', 5): b'\033[5 q',
}
for args, expected in cases.items():
    got = subprocess.check_output(['tput', '-T', 'trout', *map(str, args)], env=env)
    if got != expected:
        sys.exit(f'{args} generated {got!r}, expected {expected!r}')
print(f'{len(cases)} terminfo expansions passed')
