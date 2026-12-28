"""Use the LLVM per-file counters so dependencies and integration drivers never count."""
from pathlib import Path
import json
import sys

def summarize(path):
    data = json.loads(Path(path).read_text())['data'][0]['files']
    src = Path('src').resolve()
    files = {p.relative_to(src): item['summary'] for item in data
             if (p := Path(item['filename']).resolve()).is_relative_to(src)}
    if len(files) < 50 or Path('parser.rs') not in files:
        raise ValueError('missing product coverage files')
    def metric(name, samples):
        count = sum(s[name]['count'] for s in samples)
        hits = sum(s[name]['covered'] for s in samples)
        if not count or hits > count:
            raise ValueError(f'invalid {name} counters')
        return {'covered': hits, 'count': count, 'percent': 100*hits/count}
    return {**{k:metric(k,files.values()) for k in ['lines','branches']},
            'parser_branches':metric('branches',[files[Path('parser.rs')]])}

if __name__ == '__main__':
    report = summarize('target/instrument/coverage/coverage.json')
    print(json.dumps(report, indent=2))
    for key, floor in [('lines',63),('branches',55),('parser_branches',75)]:
        if report[key]['percent'] < floor:
            sys.exit(f'{key} below regression floor {floor}%')
