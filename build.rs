//! Build script. Without the `transcribe` feature it runs no compiler: no C or C++ enters the build,
//! and `cargo build` needs only a Rust toolchain. (It always sets the `has_transcribe` cfg when
//! either transcription feature is on, so the Rust code can name "some transcription backend"
//! without spelling out both features.)
//!
//! With the `transcribe` feature (the speech engine built into vframe) it compiles the speech engine (the vendored whisper.cpp release under
//! `vendor/whisper.cpp`, plus the C++ boundary in `csrc/vframe_whisper.cpp`) into one static
//! library and links it. It drives the C and C++ compilers directly, with no CMake and no build
//! dependency.
//!
//! The compiler comes from `CC`/`CXX` (or `CC_<target>`/`CXX_<target>`), `cc`/`c++` otherwise, and
//! `ar` from `AR`.
//!
//! Layout of the build, and why:
//!
//! * Only the ggml CPU backend (`vendor/whisper.cpp/ggml/src/ggml-cpu`) is compiled for a newer
//!   instruction set: x86-64 with AVX2, FMA, F16C and BMI2 (the "haswell" level of upstream's own
//!   CPU variants), or Apple Silicon with the dot-product extension. Everything else, including
//!   the C++ boundary and the model loader, is compiled for the plain baseline of the target, so
//!   nothing in the program that runs at startup needs those instructions. `src/transcribe/cpu.rs`
//!   checks the CPU before the engine is first used.
//! * `-march=native` is never used, so a build does not depend on the machine that made it.
//! * No source path is left in the objects: `-ffile-prefix-map` rewrites the checkout and the
//!   build directory, and no debug information is produced.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const WHISPER_VERSION: &str = "1.9.6";

/// Sources compiled with the baseline flags of the target.
const BASE_SOURCES: &[&str] = &[
    "vendor/whisper.cpp/ggml/src/ggml.c",
    "vendor/whisper.cpp/ggml/src/ggml.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-alloc.c",
    "vendor/whisper.cpp/ggml/src/ggml-backend.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-backend-meta.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-backend-dl.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-backend-reg.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-opt.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-quants.c",
    "vendor/whisper.cpp/ggml/src/ggml-threading.cpp",
    "vendor/whisper.cpp/ggml/src/gguf.cpp",
    "vendor/whisper.cpp/src/whisper.cpp",
    // not vendor/whisper.cpp/src/aneforge/whisper-aneforge.cpp: on Apple Silicon that file loads a
    // library named by an environment variable, which vframe does not use; the stub has the same
    // entry points as upstream's build for every other platform
    "csrc/vframe_aneforge_stub.cpp",
    "csrc/vframe_whisper.cpp",
];

/// The ggml CPU backend: the only sources compiled for the newer instruction set.
const CPU_SOURCES: &[&str] = &[
    "vendor/whisper.cpp/ggml/src/ggml-cpu/ggml-cpu.c",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/ggml-cpu.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/repack.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/hbm.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/quants.c",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/traits.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/amx/amx.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/amx/mmq.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/tiled/tiled.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/tiled/tiled-kernel.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/binary-ops.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/unary-ops.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/vec.cpp",
    "vendor/whisper.cpp/ggml/src/ggml-cpu/ops.cpp",
];

const BLAS_SOURCE: &str = "vendor/whisper.cpp/ggml/src/ggml-blas/ggml-blas.cpp";

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    C,
    Cxx,
}

struct Job {
    src: PathBuf,
    obj: PathBuf,
    lang: Lang,
    args: Vec<String>,
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(has_transcribe)");
    if env::var_os("CARGO_FEATURE_TRANSCRIBE").is_some() || env::var_os("CARGO_FEATURE_TRANSCRIBE_EXTERNAL").is_some() {
        println!("cargo:rustc-cfg=has_transcribe");
    }
    if env::var_os("CARGO_FEATURE_TRANSCRIBE").is_none() {
        return;
    }
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    for v in ["CC", "CXX", "AR", "CFLAGS", "CXXFLAGS"] {
        println!("cargo:rerun-if-env-changed={v}");
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let target = env::var("TARGET").expect("TARGET");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let is_apple = os == "macos";

    let supported = (arch == "x86_64" && os == "linux") || (arch == "aarch64" && os == "macos");
    if !supported {
        panic!("the `transcribe` feature builds for x86-64 Linux and for macOS on Apple Silicon; target {target} is not supported");
    }

    // ggml's version header, which upstream generates with CMake.
    let inc_gen = out.join("include");
    fs::create_dir_all(&inc_gen).expect("create the generated include directory");
    fs::write(
        inc_gen.join("ggml-version.h"),
        format!("#pragma once\n\n#define GGML_VERSION \"1.0.0\"\n#define GGML_COMMIT  \"whisper.cpp-v{WHISPER_VERSION}\"\n"),
    )
    .expect("write ggml-version.h");

    let v = |p: &str| manifest.join("vendor/whisper.cpp").join(p);
    let ggml_src = v("ggml/src");

    // Flags every file gets.
    let mut common: Vec<String> = vec![
        "-O3".into(),
        "-DNDEBUG".into(),
        "-fPIC".into(),
        "-pthread".into(),
        "-w".into(),
        "-ffunction-sections".into(),
        "-fdata-sections".into(),
        // no build path survives in the objects (`__FILE__`, assertion text)
        format!("-ffile-prefix-map={}=.", manifest.display()),
        format!("-ffile-prefix-map={}=/out", out.display()),
        "-DGGML_SCHED_MAX_COPIES=4".into(),
        "-DGGML_USE_CPU".into(),
        format!("-DWHISPER_VERSION=\"{WHISPER_VERSION}\""),
        "-D_XOPEN_SOURCE=600".into(),
    ];
    if os == "linux" {
        common.push("-D_GNU_SOURCE".into());
    }
    if is_apple {
        common.push("-D_DARWIN_C_SOURCE".into());
        common.push("-DGGML_USE_BLAS".into());
    }
    for inc in [v("include"), v("src"), v("ggml/include"), ggml_src.clone(), inc_gen.clone()] {
        common.push(format!("-I{}", inc.display()));
    }

    // Extra flags for the CPU backend only.
    let mut cpu: Vec<String> = vec!["-DGGML_USE_CPU_REPACK".into(), format!("-I{}", ggml_src.join("ggml-cpu").display())];
    let arch_dir = if arch == "x86_64" {
        for f in ["-msse4.2", "-mf16c", "-mfma", "-mbmi2", "-mavx", "-mavx2"] {
            cpu.push(f.into());
        }
        for d in ["GGML_SSE42", "GGML_F16C", "GGML_FMA", "GGML_BMI2", "GGML_AVX", "GGML_AVX2"] {
            cpu.push(format!("-D{d}"));
        }
        "x86"
    } else {
        // Apple Silicon: the same level as upstream's `apple_m1` CPU variant.
        cpu.push("-march=armv8.2-a+dotprod".into());
        cpu.push("-DGGML_USE_DOTPROD".into());
        "arm"
    };
    if is_apple {
        for d in ["GGML_USE_ACCELERATE", "ACCELERATE_NEW_LAPACK", "ACCELERATE_LAPACK_ILP64"] {
            cpu.push(format!("-D{d}"));
        }
    }

    let obj_dir = out.join("obj");
    fs::create_dir_all(&obj_dir).expect("create the object directory");
    let mut jobs: Vec<Job> = Vec::new();
    let mut add = |rel: &str, extra: &[String]| {
        let src = manifest.join(rel);
        let lang = if rel.ends_with(".c") { Lang::C } else { Lang::Cxx };
        let obj = obj_dir.join(format!("{}.o", rel.replace('/', "__")));
        let mut args = common.clone();
        args.extend(extra.iter().cloned());
        jobs.push(Job { src, obj, lang, args });
    };
    for s in BASE_SOURCES {
        add(s, &[]);
    }
    for s in CPU_SOURCES {
        add(s, &cpu);
    }
    add(&format!("vendor/whisper.cpp/ggml/src/ggml-cpu/arch/{arch_dir}/quants.c"), &cpu);
    add(&format!("vendor/whisper.cpp/ggml/src/ggml-cpu/arch/{arch_dir}/repack.cpp"), &cpu);
    if is_apple {
        let blas: Vec<String> = ["ACCELERATE_NEW_LAPACK", "ACCELERATE_LAPACK_ILP64", "GGML_BLAS_USE_ACCELERATE"].iter().map(|d| format!("-D{d}")).collect();
        add(BLAS_SOURCE, &blas);
    }

    let cc = tool("CC", &target, "cc");
    let cxx = tool("CXX", &target, "c++");
    let ar = env::var("AR").unwrap_or_else(|_| "ar".to_string());
    let user_cflags: Vec<String> = split_flags(&env::var("CFLAGS").unwrap_or_default());
    let user_cxxflags: Vec<String> = split_flags(&env::var("CXXFLAGS").unwrap_or_default());

    compile_all(&jobs, &cc, &cxx, &user_cflags, &user_cxxflags, &manifest);

    let lib = out.join("libvframe_engine.a");
    let _ = fs::remove_file(&lib);
    let mut ar_cmd = Command::new(&ar);
    ar_cmd.arg("crs").arg(&lib);
    for j in &jobs {
        ar_cmd.arg(&j.obj);
    }
    let st = ar_cmd.status().unwrap_or_else(|e| panic!("could not run `{ar}`: {e}"));
    if !st.success() {
        panic!("`{ar}` failed to build {}", lib.display());
    }

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=vframe_engine");
    if is_apple {
        println!("cargo:rustc-link-lib=c++");
        println!("cargo:rustc-link-lib=framework=Accelerate");
    } else {
        println!("cargo:rustc-link-lib=stdc++");
        println!("cargo:rustc-link-lib=m");
    }
}

/// `CC_x86_64_unknown_linux_musl`, then `CC_x86_64-unknown-linux-musl`, then `CC`, then the default.
fn tool(var: &str, target: &str, default: &str) -> String {
    for k in [format!("{var}_{}", target.replace('-', "_")), format!("{var}_{target}"), var.to_string()] {
        if let Ok(v) = env::var(&k) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    default.to_string()
}

fn split_flags(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

fn compile_all(jobs: &[Job], cc: &str, cxx: &str, user_c: &[String], user_cxx: &[String], manifest: &Path) {
    let next = Mutex::new(0usize);
    let failure: Mutex<Option<String>> = Mutex::new(None);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 16);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = {
                    let mut g = next.lock().unwrap();
                    let i = *g;
                    *g += 1;
                    i
                };
                if i >= jobs.len() || failure.lock().unwrap().is_some() {
                    return;
                }
                let j = &jobs[i];
                let (prog, std_flag, user) = match j.lang {
                    Lang::C => (cc, "-std=c11", user_c),
                    Lang::Cxx => (cxx, "-std=c++17", user_cxx),
                };
                // the source is named relative to the checkout so `__FILE__` carries no absolute path
                let rel = j.src.strip_prefix(manifest).unwrap_or(&j.src);
                let out = Command::new(prog).current_dir(manifest).arg(std_flag).args(&j.args).args(user).arg("-c").arg(rel).arg("-o").arg(&j.obj).output();
                let msg = match out {
                    Ok(o) if o.status.success() => None,
                    Ok(o) => Some(format!("compiling {} failed:\n{}", rel.display(), String::from_utf8_lossy(&o.stderr))),
                    Err(e) => Some(format!("could not run the compiler `{prog}` for {}: {e}", rel.display())),
                };
                if let Some(m) = msg {
                    let mut f = failure.lock().unwrap();
                    if f.is_none() {
                        *f = Some(m);
                    }
                    return;
                }
            });
        }
    });
    if let Some(m) = failure.into_inner().unwrap() {
        panic!("{m}");
    }
}
