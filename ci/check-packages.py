"""Verify the staged release packages and build unlocked Rust 1.87 consumers."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
PACKAGES = ("parse-it-codegen", "parse-it-macros", "parse-it")
REQUIRES = {"parse-it-macros": "parse-it-codegen", "parse-it": "parse-it-macros"}

MAIN = """use parser_runtime::{parse_it, ParseIt};

parse_it! {
    #[lexer]
    #[parse_it(crate = "::parser_runtime")]
    mod lex {
        pub Words -> &'src str { r"[a-z]+" => self, }
    }

    #[parser]
    #[parse_it(crate = "::parser_runtime")]
    #[path = "src/grammar/mod.pit"]
    mod grammar;
}

fn main() {
    let source = String::from("parse-it");
    let parser = grammar::Top::default();
    let word = parser.parse(&source[..5]).unwrap();
    assert_eq!(word.as_ptr(), source.as_ptr());
    assert_eq!(word, "parse");
    assert!(parser.parse(&source).is_err());
}
"""


def run(cargo, *args, cwd, capture=False, env=None):
    command = [*cargo, *args]
    print("+", *command, flush=True)
    return subprocess.run(
        command, cwd=cwd, env=env, check=True, text=True, stdout=subprocess.PIPE if capture else None
    ).stdout


def check_macro_diagnostics(cargo, consumer, target, env):
    grammar = consumer / "src" / "grammar"
    (grammar / "rejected.pit").write_text(
        "type Lexer = parser_runtime::CharLexer;\n"
        "pub Broken -> () { DoesNotExist => (), }\n"
    )
    binary = consumer / "src" / "bin"
    binary.mkdir()
    (binary / "invalid.rs").write_text("""use parser_runtime::parse_it;

parse_it! {
    #[parser]
    #[parse_it(crate = "::parser_runtime")]
    #[path = "src/grammar/rejected.pit"]
    mod rejected;
}

parse_it! {
    #[lexer]
    #[parse_it(crate = "::parser_runtime")]
    mod lex {
        pub Tokens -> () { r"[" => (), }
    }
}

fn main() {}
""")
    command = [*cargo, "check", "--locked", "--bin", "invalid", "--target-dir", str(target)]
    print("+", *command, flush=True)
    result = subprocess.run(command, cwd=consumer, env=env, capture_output=True, text=True)
    assert result.returncode != 0, "invalid parser and lexer must fail to compile"
    assert "proc macro panicked" not in result.stderr, result.stderr
    for diagnostic in ("rejected.pit", "Parser `DoesNotExist` not found", "invalid lexer regex"):
        assert diagnostic in result.stderr, result.stderr
    print("File-backed parser and invalid lexer report DSL errors through rustc.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--msrv-bin", type=Path, help="Use an unpacked Rust 1.87.0 toolchain")
    args = parser.parse_args()
    env = os.environ.copy()
    msrv_cargo = ["cargo", "+1.87.0"]
    msrv_rustc = ["rustc", "+1.87.0"]
    if args.msrv_bin:
        bin_dir = args.msrv_bin.resolve()
        msrv_cargo = [str(bin_dir / "cargo")]
        msrv_rustc = [str(bin_dir / "rustc")]
        env["PATH"] = str(bin_dir) + os.pathsep + env["PATH"]
    for tool in (msrv_cargo, msrv_rustc):
        version = run(tool, "--version", cwd=ROOT, capture=True, env=env)
        assert version.split()[1] == "1.87.0", version

    release = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    expected_files = {}
    for name in PACKAGES:
        fixtures = {p.relative_to(ROOT / name).as_posix() for p in (ROOT / name).rglob("*.pit")}
        expected_files[name] = fixtures | {"Cargo.toml", "README.md", "LICENSE", "src/lib.rs"}
        listed = run(["cargo"], "package", "--locked", "--list", "-p", name, cwd=ROOT, capture=True)
        assert expected_files[name] <= set(listed.splitlines()), (name, listed)

    with tempfile.TemporaryDirectory(prefix="parse-it-packages-") as temp:
        directory = Path(temp)
        target = directory / "target"
        # Cargo builds the normalized tarballs against its staged registry in dependency order.
        run(["cargo"], "package", "--locked", "--workspace", "--target-dir", str(target), cwd=ROOT)
        archives = directory / "archives"
        patches = []
        for name in PACKAGES:
            package = f"{name}-{release}"
            with tarfile.open(target / "package" / f"{package}.crate") as archive:
                archive.extractall(archives, filter="data")
            unpacked = archives / package
            for filename in expected_files[name]:
                assert (unpacked / filename).is_file(), (name, filename)
            for filename in ("README.md", "LICENSE"):
                assert (unpacked / filename).read_bytes() == (ROOT / filename).read_bytes(), name
            manifest = tomllib.loads((unpacked / "Cargo.toml").read_text())
            assert manifest["package"]["rust-version"] == "1.87", name
            if dependency := REQUIRES.get(name):
                assert manifest["dependencies"][dependency] == {"version": f"={release}"}, name
            patches.append(f"{name} = {{ path = {json.dumps(unpacked.as_posix())} }}")

        for edition in ("2021", "2024"):
            consumer = directory / f"consumer-{edition}"
            src = consumer / "src"
            (src / "grammar").mkdir(parents=True)
            (src / "main.rs").write_text(MAIN)
            (src / "grammar" / "mod.pit").write_text(
                "type Lexer = crate::lex::Words;\n"
                "mod word;\nuse word::Word;\n"
                "pub Top -> &'src str { Word => self, }\n"
            )
            (src / "grammar" / "word.pit").write_text(
                "pub(super) Word -> &'src str { <&'src str> => self, }\n"
            )
            (consumer / "Cargo.toml").write_text(
                f'[package]\nname = "consumer-{edition}"\nversion = "0.0.0"\n'
                f'edition = "{edition}"\nrust-version = "1.87"\n\n[dependencies]\n'
                f'parser_runtime = {{ package = "parse-it", version = "={release}" }}\n'
                "\n[patch.crates-io]\n" + "\n".join(patches) + "\n"
            )
            assert not (consumer / "Cargo.lock").exists()
            # The three patches come from the tarballs. All other dependencies resolve
            # from crates.io using the downstream edition's default resolver.
            msrv_target = directory / "msrv-target"
            run(msrv_cargo, "run", "--target-dir", str(msrv_target), cwd=consumer, env=env)
            run(msrv_cargo, "tree", "--locked", cwd=consumer, env=env)
            if edition == "2021":
                check_macro_diagnostics(msrv_cargo, consumer, msrv_target, env)


if __name__ == "__main__":
    main()
