from pathlib import Path
import subprocess
import tempfile
import shutil

with tempfile.TemporaryDirectory(dir="target") as directory:
    root=Path(directory)
    for name in ["Cargo.toml","Cargo.lock","testing/contract.rs"]:
        (root/name).parent.mkdir(parents=True,exist_ok=True)
        shutil.copy(name,root/name)
    for name in ["crates","testing/toy-driver","testing/toy-simulator","testing/g2-simulator","testing/protocol-tests", "testing/session-tests"]:
        shutil.copytree(name,root/name)
    source=root/"testing/g2-simulator/src/lib.rs"
    text=source.read_text()
    changed=text.replace("self.due = Some(self.now.saturating_add(500));","self.due = None;")
    if text==changed:
        raise SystemExit("Missing mutation site")
    source.write_text(changed)
    run=subprocess.run(["cargo","test","--locked","-p","g2-simulator","--test","contract","dual_lens_contract","--","--exact"],cwd=root,capture_output=True,text=True)
    print(run.stdout)
    if run.returncode!=101 or "left: None" not in run.stdout or "right: Some(Tap)" not in run.stdout:
        raise SystemExit(run.stderr or "Mutation escaped the contract")
