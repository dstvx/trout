"""Map the Cargo release identity to versions understood by package managers."""
import re
import sys
import tomllib
from pathlib import Path


def versions(version):
    if not re.fullmatch(r"(?:0\.1\.0|[1-9][0-9]{3}\.(?:[1-9]|1[0-2])\.(?:0|[1-9][0-9]*)(?:-rc\.[1-9][0-9]*)?)", version):
        raise ValueError(f"Invalid release version {version!r}, expected YEAR.MONTH.REVISION[-rc.N]")
    return {"source": version, "deb": version.replace("-rc.", "~rc"),
            "arch": version.replace("-rc.", "rc"), "recipe": version.replace("-rc.", "_rc")}


if __name__ == "__main__":
    version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    print(versions(version)[sys.argv[1]])
