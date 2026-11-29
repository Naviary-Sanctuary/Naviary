use crate::{native::Native, nir};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

const HEADER: &[u8] = concat!(
    include_str!("../runtime/naviary.h"),
    "\n/* Bundled Unicode character data\n",
    include_str!("../runtime/UNICODE-LICENSE.txt"),
    "*/\n"
)
.as_bytes();
const ARCHIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/libnaviary_runtime.a"));
static SERIAL: AtomicU64 = AtomicU64::new(0);

/// Stage generated files together on the destination filesystem so a failed
/// compilation cannot truncate an existing executable.
pub struct BuildDir(PathBuf);

impl BuildDir {
    pub fn create(parent: &Path) -> io::Result<Self> {
        loop {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".naviary-{}-{serial}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn clang(&self, args: &[&str]) -> Result<(), String> {
        let clang = env::var_os("CLANG").unwrap_or_else(|| "clang".into());
        let result = Command::new(clang)
            .current_dir(&self.0)
            .args(args)
            .output()
            .map_err(|e| format!("cannot start Clang: {e}"))?;
        if result.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Clang failed:\n{}",
                String::from_utf8_lossy(&result.stderr).trim()
            ))
        }
    }

    pub fn compile(&self, program: &nir::Program) -> Result<(), String> {
        let native = Native::lower(program);
        [
            ("naviary.h", HEADER),
            ("program.c", native.program.as_bytes()),
            ("maps.c", native.metadata.as_bytes()),
        ]
        .iter()
        .try_for_each(|(name, bytes)| fs::write(self.0.join(name), bytes))
        .map_err(|e| e.to_string())?;
        self.clang(&[
            "-std=c11",
            "-O2",
            "-S",
            "-emit-llvm",
            "program.c",
            "-o",
            "program.ll",
        ])?;
        self.clang(&[
            "-std=c11",
            "-O2",
            "-S",
            "-emit-llvm",
            "maps.c",
            "-o",
            "maps.ll",
        ])
    }

    pub fn build(&self, program: &nir::Program) -> Result<PathBuf, String> {
        self.build_with(program, &[], None)
    }

    pub fn build_with(
        &self,
        program: &nir::Program,
        links: &[PathBuf],
        library_name: Option<&str>,
    ) -> Result<PathBuf, String> {
        let native = Native::lower(program);
        // Compile the runtime with its caller so LLVM can inline operations and see type descriptors.
        let source = format!(
            "{}\n{}\n{}",
            include_str!("../runtime/naviary.c"),
            native.metadata,
            native.program
        );
        fs::write(self.0.join("naviary.h"), HEADER)
            .and_then(|_| {
                fs::write(
                    self.0.join("unicode_tables.h"),
                    include_bytes!("../runtime/unicode_tables.h"),
                )
            })
            .and_then(|_| fs::write(self.0.join("app.c"), source))
            .map_err(|e| e.to_string())?;
        let mut link_paths = Vec::with_capacity(links.len());
        for link in links {
            let path = link.to_str().ok_or("link path requires UTF-8")?;
            // Win32 verbatim paths stop Clang resolving ".." in a linked C file's quoted includes.
            #[cfg(windows)]
            let path = match link.components().next() {
                Some(std::path::Component::Prefix(prefix)) => match prefix.kind() {
                    std::path::Prefix::VerbatimDisk(_) => path[4..].to_owned(),
                    std::path::Prefix::VerbatimUNC(_, _) => format!(r"\\{}", &path[8..]),
                    _ => path.to_owned(),
                },
                _ => path.to_owned(),
            };
            link_paths.push(path);
        }
        let mut args = vec!["-std=c11", "-O2", "app.c"];
        args.extend(link_paths.iter().map(AsRef::<str>::as_ref));
        let soname;
        let mut windows_dll = None;
        if program.ast.library {
            let name = library_name.ok_or("a shared library needs an output filename")?;
            soname = if cfg!(target_os = "macos") {
                format!("@rpath/{name}")
            } else {
                name.to_string()
            };
            if cfg!(windows) {
                args.extend(["-shared", "-Wl,--exclude-all-symbols"]);
                fs::create_dir(self.0.join("dll")).map_err(|e| e.to_string())?;
                windows_dll = Some(format!("dll/{name}"));
            } else {
                args.extend([
                    "-Xlinker",
                    if cfg!(target_os = "macos") {
                        "-install_name"
                    } else {
                        "-soname"
                    },
                    "-Xlinker",
                    &soname,
                    "-fPIC",
                    "-fvisibility=hidden",
                    if cfg!(target_os = "macos") {
                        "-dynamiclib"
                    } else {
                        "-shared"
                    },
                ]);
            }
            let mut header = String::from(
                "#pragma once\n#include <stdint.h>\n#include <stdbool.h>\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n",
            );
            for f in &program.ast.functions {
                if let Some(symbol) = program
                    .ast
                    .foreign
                    .get(&f.name)
                    .filter(|_| f.body.is_some())
                {
                    header.push_str(&format!("#ifdef {symbol}\n#error \"C macro conflicts with exported symbol {symbol}\"\n#endif\n"));
                    header.push_str(&f.c_signature(symbol, true));
                    header.push_str(";\n");
                }
            }
            if cfg!(windows) {
                header.push_str("/* Release runtime workers before unloading this DLL. */\nbool na_library_shutdown(void);\n");
            }
            header.push_str("#ifdef __cplusplus\n}\n#endif\n");
            fs::write(self.0.join("exports.h"), header).map_err(|e| e.to_string())?;
            // Check against the build target's actual typedefs and macros before publishing the library.
            self.clang(&[
                "-std=c11",
                "-fsyntax-only",
                "-x",
                "c",
                "-Wno-pragma-once-outside-header",
                "exports.h",
            ])?;
        } else if cfg!(target_os = "macos") {
            args.push("-Wl,-dead_strip");
        } else if cfg!(target_os = "linux") || cfg!(windows) {
            args.extend([
                "-ffunction-sections",
                "-fdata-sections",
                "-Wl,--gc-sections",
            ]);
        }
        let artifact = if cfg!(windows) {
            args.push("-Wl,-Bstatic,-lwinpthread,-Bdynamic");
            if program.ast.library {
                "app.dll"
            } else {
                "app.exe"
            }
        } else {
            "app"
        };
        args.extend([
            "-pthread",
            "-lm",
            "-o",
            windows_dll.as_deref().unwrap_or(artifact),
        ]);
        self.clang(&args)?;
        if let Some(dll) = windows_dll {
            fs::rename(self.0.join(dll), self.0.join(artifact)).map_err(|e| e.to_string())?;
        }
        Ok(self.0.join(artifact))
    }

    pub fn link(&self) -> Result<PathBuf, String> {
        fs::write(self.0.join("libnaviary_runtime.a"), ARCHIVE).map_err(|e| e.to_string())?;
        let mut args = vec!["-O2", "program.ll", "maps.ll", "libnaviary_runtime.a"];
        let artifact = if cfg!(windows) {
            args.push("-Wl,-Bstatic,-lwinpthread,-Bdynamic");
            "app.exe"
        } else {
            "app"
        };
        args.extend(["-pthread", "-lm", "-o", artifact]);
        self.clang(&args)?;
        Ok(self.0.join(artifact))
    }

    pub fn install_runtime(&self, dir: &Path) -> io::Result<()> {
        fs::write(self.0.join("libnaviary_runtime.a"), ARCHIVE)?;
        fs::write(self.0.join("naviary.h"), HEADER)?;
        self.publish(
            dir,
            [
                ("libnaviary_runtime.a", &dir.join("libnaviary_runtime.a")),
                ("naviary.h", &dir.join("naviary.h")),
            ],
        )
    }

    pub fn publish(&self, parent: &Path, outputs: [(&str, &Path); 2]) -> io::Result<()> {
        // Both IR modules form one ABI. Serialize publishers and restore the first
        // file if replacing its companion fails.
        #[cfg(windows)]
        let directory = fs::File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(parent.join(".naviary-write.lock"))?;
        #[cfg(not(windows))]
        let directory = fs::File::open(parent)?;
        directory.lock()?;
        for (_, path) in outputs {
            if path.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::IsADirectory,
                    path.display().to_string(),
                ));
            }
        }
        let [(first, dest), (second, companion)] = outputs;
        let previous = self.0.join("previous");
        let existed = match fs::hard_link(dest, &previous) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        fs::rename(self.0.join(first), dest)?;
        if let Err(e) = fs::rename(self.0.join(second), companion) {
            if existed {
                fs::rename(previous, dest)?;
            } else {
                fs::remove_file(dest)?;
            }
            return Err(e);
        }
        Ok(())
    }
}

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
