//! Compila whisper.cpp y la parte de CPU de ggml. Sólo necesita el compilador
//! de C++ que ya hace falta para Rust en Windows.

fn main() {
    println!("cargo:rerun-if-changed=whisper.cpp");
    println!("cargo:rerun-if-changed=src/shim.cpp");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64") {
        return;
    }
    let root = "whisper.cpp/ggml/src";
    let base = |cpp: bool| {
        let mut build = cc::Build::new();
        build
            .cpp(cpp)
            .includes(["whisper.cpp/include", "whisper.cpp/ggml/include", "whisper.cpp/ggml/src", "whisper.cpp/ggml/src/ggml-cpu"])
            // También al compilar sin optimizar: sin ello es decenas de veces más lento.
            .opt_level(2)
            .define("NDEBUG", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("GGML_USE_CPU", None)
            .define("GGML_SCHED_MAX_COPIES", "4")
            .define("GGML_VERSION", "\"nexara\"")
            .define("GGML_COMMIT", "\"nexara\"")
            .define("WHISPER_VERSION", "\"nexara\"")
            .warnings(false)
            // `__FILE__` sin la carpeta de este equipo, que lleva el nombre de usuario.
            .flag(format!("/d1trimfile:{}\\", std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default()));
        if cpp {
            build.std("c++17").flag("/EHsc").flag("/utf-8");
        } else {
            build.std("c11").flag("/utf-8");
        }
        build
    };
    let files = |names: &[&str]| names.iter().map(|n| format!("{root}/{n}")).collect::<Vec<_>>();
    // Las instrucciones AVX2, sólo en los cálculos: quien los llama mira antes si
    // el procesador las tiene.
    let fast = |build: &mut cc::Build| {
        build.flag("/arch:AVX2").define("GGML_AVX2", None).define("GGML_FMA", None).define("GGML_F16C", None).define("GGML_BMI2", None);
    };
    let mut cpu = base(true);
    fast(&mut cpu);
    cpu.files(files(&[
        "ggml-cpu/ggml-cpu.cpp",
        "ggml-cpu/repack.cpp",
        "ggml-cpu/hbm.cpp",
        "ggml-cpu/traits.cpp",
        "ggml-cpu/amx/amx.cpp",
        "ggml-cpu/amx/mmq.cpp",
        "ggml-cpu/binary-ops.cpp",
        "ggml-cpu/unary-ops.cpp",
        "ggml-cpu/vec.cpp",
        "ggml-cpu/ops.cpp",
        "ggml-cpu/arch/x86/repack.cpp",
    ]))
    .compile("nexara-ggml-cpu-cpp");
    let mut cpu = base(false);
    fast(&mut cpu);
    cpu.files(files(&["ggml-cpu/ggml-cpu.c", "ggml-cpu/quants.c", "ggml-cpu/arch/x86/quants.c"])).compile("nexara-ggml-cpu-c");
    base(false).files(files(&["ggml.c", "ggml-alloc.c", "ggml-quants.c"])).compile("nexara-ggml-c");
    base(true)
        .files(files(&["ggml.cpp", "ggml-backend.cpp", "ggml-backend-reg.cpp", "ggml-opt.cpp", "ggml-threading.cpp", "gguf.cpp"]))
        .file("whisper.cpp/src/whisper.cpp")
        .file("src/shim.cpp")
        .compile("nexara-whisper-cpp");
    println!("cargo:rustc-link-lib=advapi32");
}
