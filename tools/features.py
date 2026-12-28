"""Print the effective feature sets, including Cargo's transitive feature edges."""
from pathlib import Path
import sys
import tomllib


def enabled(roots):
    selected = set()
    todo = list(roots)
    while todo:
        name = todo.pop()
        if name in selected or name.startswith("dep:"):
            continue
        if name not in features:
            sys.exit(f"Unknown feature {name!r}")
        selected.add(name)
        todo.extend(features[name])
    return selected


features = tomllib.loads(Path("Cargo.toml").read_text())["features"]
regular, product, extras = (value.replace(",", " ").split() for value in sys.argv[1:])
profiles = [enabled(["default"]), enabled(regular + extras), enabled(product + extras)]
print("| Feature | Cargo | Make | Product | Also enables |")
print("|---|:---:|:---:|:---:|---|")
for name in sorted(features.keys() - {"default"}):
    flags = ["yes" if name in profile else "–" for profile in profiles]
    dependencies = ", ".join(f"`{item}`" for item in features[name])
    print("| " + " | ".join([f"`{name}`", *flags, dependencies]) + " |")
