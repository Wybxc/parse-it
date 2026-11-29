"""Compile the book's Rocq blocks in a temporary directory."""

from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def main():
    if rocq := shutil.which("rocq"):
        command = [rocq, "compile"]
    elif coqc := shutil.which("coqc"):
        command = [coqc]
    else:
        raise SystemExit("Install Rocq or Coq to run the optional semantics check.")

    directory = Path(__file__).resolve().parent / "src"
    summary = (directory / "SUMMARY.md").read_text(encoding="utf-8")
    chapters = re.findall(r"\]\((semantics/[^)\n]+\.md)\)", summary)
    pattern = re.compile(r"^```coq\n(.*?)^```[ \t]*$", re.MULTILINE | re.DOTALL)
    files = []
    for chapter in chapters:
        path = directory / chapter
        blocks = pattern.findall(path.read_text(encoding="utf-8"))
        if blocks:
            files.append(f"(* {path.name} *)\n" + "\n".join(blocks) + "\n")
    if not files:
        raise SystemExit("No Rocq blocks in the semantics chapters.")
    with tempfile.TemporaryDirectory(prefix="parse-it-semantics-") as temporary:
        source = Path(temporary) / "Grammar.v"
        source.write_text("\n".join(files), encoding="utf-8")
        subprocess.run([*command, "-q", source.name], cwd=temporary, check=True)


if __name__ == "__main__":
    main()
