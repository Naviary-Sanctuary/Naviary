"""Exercise package resolution from the entry's directory with each compiler."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

seed, stage, runtime = (Path(arg).resolve() for arg in sys.argv[1:])
root_manifest = "package flock 0.1.0\npath birds ../새 둥지\n"
birds_manifest = "package birds 0.2.0\npath feed ../feed\n"
source = "import names.*;func main(){print(name());print(years())}"
files = {
    "flock/Naviary.pkg": root_manifest,
    "새 둥지/Naviary.pkg": birds_manifest,
    "feed/Naviary.pkg": "package feed 0.1.1\n",
    "feed/src/lib.nv": "export func seed()->int{5}",
    "새 둥지/src/lib.nv": "import feed.seed;export func age()->int{seed()+2} func privateBird()->int{0}",
    "새 둥지/src/날개.navi": 'export func 이름()->string{"Pip"}',
    "flock/src/names.nv": "export birds.age as years;export birds.날개.이름 as name;",
    "flock/src/birds.nv": "export func age()->int{0}",
}
cases = [
    ("qualified re-exports", source, {}, "", ""),
    ("package root module", "import birds;func main(){print(birds.age())}", {}, "", ""),
    ("dependency submodule", "import birds.날개 as wing;func main(){print(wing.이름())}", {}, "", ""),
    ("transitive private dependency", "import feed;func main(){}", {}, "cannot find module", "cannot find module"),
    ("private symbol", "import birds.privateBird;func main(){}", {}, "does not export", "does not export"),
    ("ambiguous dependency root", source, {"새 둥지/src/lib.navi": ""}, "ambiguous module", "ambiguous module"),
    ("ambiguous submodule", source, {"새 둥지/src/날개.nv": ""}, "ambiguous module", "ambiguous module"),
    ("source directory is not a module file", source, {"새 둥지/src/lib.navi/empty": ""}, "", ""),
    ("module cycle", source, {"새 둥지/src/lib.nv":"import nested;export func age()->int{1}", "새 둥지/src/nested.nv":"import lib;"}, "cyclic imports", "cyclic imports"),
    ("missing dependency directory", source, {"flock/Naviary.pkg":"package flock 0.1.0\npath gone ../gone\n"}, "gone", "dependency directory"),
    ("missing dependency manifest", source, {"새 둥지/Naviary.pkg":None}, "Naviary.pkg", "Naviary.pkg"),
    ("incorrect dependency name", source, {"새 둥지/Naviary.pkg":"package other 1.0.0\n"}, "dependency is named", "dependency is named"),
    ("package cycle", source, {"feed/Naviary.pkg":"package feed 0.1.1\npath flock ../flock\n"}, "cyclic package dependency", "cyclic package dependency"),
    ("conflicting identity", source, {"flock/Naviary.pkg":root_manifest+"path feed ../other\n", "other/Naviary.pkg":"package feed 0.1.1\n"}, "resolves to both", "resolves to both"),
    ("missing lock", source, {"flock/Naviary.lock":None}, "pkg lock", "pkg lock"),
    ("changed dependency version", source, {"feed/Naviary.pkg":"package feed 0.1.2\n"}, "is stale", "is stale"),
    ("changed dependency spelling", source, {"flock/Naviary.pkg":root_manifest.replace("../새 둥지",".././새 둥지")}, "is stale", "is stale"),
    ("CRLF lock", source, {}, "", ""),
    ("mixed newline lock", source, {}, "", ""),
    ("stale CRLF lock", source, {"feed/Naviary.pkg":"package feed 0.1.2\n"}, "is stale", "is stale"),
    ("bare CR in lock", source, {}, "is stale", "is stale"),
    ("missing final newline", source, {}, "is stale", "is stale"),
    ("lock mismatch", source, {"flock/Naviary.lock":"# Naviary package lock v2\n"}, "is stale", "is stale"),
    ("lock is a directory", source, {"flock/Naviary.lock":None,"flock/Naviary.lock/child":""}, "pkg lock", "pkg lock"),
    ("no dependency no lock", "func main(){}", {"flock/Naviary.pkg":"package flock 1.0.0\n","flock/Naviary.lock":None}, "", ""),
    ("manifest encoding", source, {"flock/Naviary.pkg":b"package flock \xff"}, "UTF-8", "UTF-8"),
    ("dependency source encoding", source, {"새 둥지/src/lib.nv":b"//\xff"}, "UTF-8", "UTF-8"),
    ("whitespace and comments", source, {"flock/Naviary.pkg":" # comment\r\npackage\u2003flock\t0.1.0\r\npath birds ../새 둥지\n"}, "", ""),
    ("diamond dependency", source, {"flock/Naviary.pkg":root_manifest+"path feed ../feed\n"}, "", ""),
    ("added package with boundary whitespace", "import weather;func main(){print(weather.humidity())}", {}, "", ""),
    ("added package with native separator", "import weather;func main(){print(weather.humidity())}", {}, "", ""),
    ("absolute package path", source, {}, "", ""),
    ("rooted dependency on a UNC share", source, {}, "", ""),
    ("package directory symlink", source, {}, "", ""),
    ("plain nearest src", "import names;func main(){print(names.value())}", {"flock/Naviary.pkg":None,"flock/src/names.nv":"export func value()->int{5}"}, "", ""),
]
for content, error in [
    ("# empty\n","missing package declaration"), ("package","expected 'package NAME VERSION'"),
    ("package flock","missing value"), ("package 새 1.0.0","package names must be identifiers"),
    ("package std 1.0.0","package names must be identifiers"), ("package b@rd 1.0.0","package names must be identifiers"),
    ("package flock 1.2","expected numeric"), ("package flock 1..3","expected numeric"),
    ("package flock +1.0.0","expected numeric"), ("package flock 4294967296.0.0","expected numeric"),
    ("package flock 1.0.0\npackage flock 1.0.0","unexpected or duplicate manifest directive"),
    ("source flock here","unexpected or duplicate manifest directive"),
    ("package flock 1.0.0\npath birds b\npath birds c","duplicate dependency"),
]:
    cases.append((content, source, {"flock/Naviary.pkg":content},error,error))

passed = 0
for label, code, changes, seed_error, stage_error in cases:
    with tempfile.TemporaryDirectory() as temp:
        tree=Path(temp)
        app=tree/"flock"
        entry=app/"src/중첩/main.navi"
        entry.parent.mkdir(parents=True)
        entry.write_bytes(code.encode())
        for key, value in files.items():
            file=tree/key
            file.parent.mkdir(parents=True,exist_ok=True)
            file.write_bytes(value.encode())
        if label.startswith("added package with "):
            if label.endswith("whitespace") and os.name=="nt":
                continue
            if label.endswith("whitespace"):
                folder=app/"\u2003날씨 "
                argument=folder.name
                spelling="./"+folder.name+"/."
            elif os.name=="nt":
                folder=tree/"weather"
                argument="..\\weather"
                spelling="../weather"
            else:
                folder=tree/"weather\\extra"
                argument="../"+folder.name
                spelling=argument
            (folder/"src").mkdir(parents=True)
            (folder/"Naviary.pkg").write_bytes(b"package weather 0.1.0\n")
            (folder/"src/lib.nv").write_bytes(b"export func humidity()->int{50}")
            subprocess.run([seed,"pkg","add",argument],cwd=app,check=True,capture_output=True,timeout=30)
            for filename,line in [("Naviary.pkg","path weather "),("Naviary.lock","path flock weather ")]:
                if (line+spelling).encode() not in (app/filename).read_bytes().splitlines():
                    sys.exit(f"{label}: {filename} has the wrong dependency spelling")
            subprocess.run([seed,"pkg","check"],cwd=app,check=True,capture_output=True,timeout=30)
        if label=="rooted dependency on a UNC share":
            if os.name!="nt" or not tree.drive.endswith(":"):
                continue
            share=Path("//localhost/"+tree.drive[0]+"$")
            remote=share/(tree/"새 둥지").relative_to(tree.anchor)
            if not remote.is_dir():
                continue
            (app/"Naviary.pkg").write_bytes(root_manifest.replace("../새 둥지",str(remote)).encode())
            rooted="\\"+str((tree/"feed").relative_to(tree.anchor))
            (tree/"새 둥지/Naviary.pkg").write_bytes(birds_manifest.replace("../feed",rooted).encode())
        if label=="absolute package path":
            (app/"Naviary.pkg").write_bytes(root_manifest.replace("../새 둥지",str(tree/"새 둥지")).encode())
        if label=="package directory symlink":
            try:
                (tree/"alias").symlink_to(tree/"새 둥지",target_is_directory=True)
            except OSError:
                continue
            (app/"Naviary.pkg").write_bytes(root_manifest.replace("../새 둥지","../alias").encode())
        if label=="diamond dependency":
            (app/"Naviary.pkg").write_bytes(changes["flock/Naviary.pkg"].encode())
        subprocess.run([seed,"pkg","lock"],cwd=app,check=True,capture_output=True,timeout=30)
        if label in ("CRLF lock", "mixed newline lock", "stale CRLF lock", "bare CR in lock", "missing final newline"):
            lock=app/"Naviary.lock"
            original=lock.read_bytes()
            if label=="bare CR in lock":
                lock.write_bytes(original.replace(b"\n",b"\r",1))
            elif label=="missing final newline":
                lock.write_bytes(original[:-1])
            else:
                lock.write_bytes(original.replace(b"\n",b"\r\n",1 if label=="mixed newline lock" else -1))
        for key,value in changes.items():
            file=tree/key
            if value is None:
                file.unlink()
            else:
                file.parent.mkdir(parents=True,exist_ok=True)
                file.write_bytes(value if isinstance(value,bytes) else value.encode())
        reference=subprocess.run([seed,"check",entry],capture_output=True,timeout=30)
        native=subprocess.run([stage],cwd=entry.parent,input=entry.read_bytes(),capture_output=True,timeout=30)
        for result,expected in ((reference,seed_error),(native,stage_error)):
            if result.returncode!=int(bool(expected)) or expected.encode() not in result.stderr:
                sys.exit(f"{label}: expected {expected!r}, exit {result.returncode}, stderr {result.stderr!r}")
        if label=="qualified re-exports":
            generated=tree/"program.c"
            generated.write_bytes(native.stdout)
            exe=tree/("program.exe" if os.name=="nt" else "program")
            flags=["-Wl,-Bstatic,-lwinpthread,-Bdynamic"] if os.name=="nt" else []
            subprocess.run([os.environ.get("CLANG") or os.environ.get("CC") or "clang","-std=c11","-O2","-Wall","-Werror",f"-I{runtime}",generated,runtime/"libnaviary_runtime.a",*flags,"-pthread","-lm","-o",exe],check=True,timeout=60)
            a=subprocess.run([seed,"run",entry],check=True,capture_output=True,timeout=60)
            b=subprocess.run([exe],check=True,capture_output=True,timeout=60)
            if a.stdout!=b"Pip\n7\n" or a.stdout!=b.stdout:
                sys.exit(f"package execution: {a.stdout!r} != {b.stdout!r}")
        passed+=1
print(f"Both compilers passed {passed} package and module checks.")
