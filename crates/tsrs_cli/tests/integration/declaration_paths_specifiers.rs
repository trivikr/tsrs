// Declaration emit names the modules of an inferred type with the options' `paths`. The program remembers those names
// (tsrs_modulespecifiers `ModuleNameCache`), so several files here print types from the same modules, with every order
// of allowed endings that their resolution modes and own imports give: extensionless names in the CommonJS files,
// `.js` in the ES modules and in the CommonJS files that already import with `.js`. `dir/index` keeps `/index` because
// `dir.ts` is next to `dir/`. Expected outputs were taken from the reference tsgo on the same project.

use std::process::Command;

const MAKE: &str = "import type { T } from \"./target\";
import type { U } from \"./dir/index\";
import type { P } from \"./plain\";
export declare function make(): { t: T; u: U; p: P };
";
const COMMON_JS: &str = "import { make } from \"@lib/make\";\nexport const v = make();\n";
const ES_MODULE: &str = "import { make } from \"@lib/make.js\";\nexport const v = make();\n";
const JS_IMPORT: &str = "import { make } from \"@lib/make\";
export { v as w } from \"./cjs1.js\";
export const v = make();
";

const EXTENSIONLESS: &str = "export declare const v: {
    t: import(\"@lib/target\").T;
    u: import(\"@lib/dir/index\").U;
    p: import(\"@lib/plain\").P;
};
";
const WITH_JS: &str = "export declare const v: {
    t: import(\"@lib/target.js\").T;
    u: import(\"@lib/dir/index.js\").U;
    p: import(\"@lib/plain/index.js\").P;
};
";

#[test]
fn several_files_name_the_same_paths_mapped_modules() {
    let dir = std::env::temp_dir()
        .join(format!("tsrs-declaration-paths-specifiers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in [
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"declaration":true,"emitDeclarationOnly":true,"module":"nodenext","rootDir":".","types":[],"paths":{"@lib/*":["./lib/*"]}},"include":["app","lib"]}"#,
        ),
        // Only a name that crosses a package boundary uses `paths`.
        ("app/package.json", r#"{"type":"commonjs"}"#),
        ("lib/package.json", r#"{"type":"commonjs"}"#),
        ("lib/target.ts", "export interface T { t: number }\n"),
        ("lib/dir/index.ts", "export interface U { u: number }\n"),
        ("lib/dir.ts", "export const sibling = 1;\n"),
        ("lib/plain/index.ts", "export interface P { p: number }\n"),
        ("lib/make.ts", MAKE),
        ("app/cjs1.ts", COMMON_JS),
        ("app/cjs2.cts", COMMON_JS),
        ("app/esm1.mts", ES_MODULE),
        ("app/esm2.mts", ES_MODULE),
        ("app/js1.ts", JS_IMPORT),
        ("app/js2.ts", JS_IMPORT),
    ] {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    let js_import = format!("export {{ v as w }} from \"./cjs1.js\";\n{WITH_JS}");
    for mode in [&["--singleThreaded"][..], &["--checkers", "4"], &["--fast"]] {
        let out_dir = format!("out{}", mode[0]);
        let out = Command::new(env!("CARGO_BIN_EXE_tsrs"))
            .args(["-p", ".", "--pretty", "false", "--outDir", &out_dir])
            .args(mode)
            .current_dir(&dir)
            .env_remove("TSRS_FAST")
            .output()
            .unwrap();
        assert_eq!(
            (out.status.code(), String::from_utf8_lossy(&out.stdout).as_ref()),
            (Some(0), ""),
            "{mode:?}, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        for (declaration, expected) in [
            ("cjs1.d.ts", EXTENSIONLESS),
            ("cjs2.d.cts", EXTENSIONLESS),
            ("esm1.d.mts", WITH_JS),
            ("esm2.d.mts", WITH_JS),
            ("js1.d.ts", &js_import),
            ("js2.d.ts", &js_import),
        ] {
            let actual =
                std::fs::read_to_string(dir.join(&out_dir).join("app").join(declaration)).unwrap();
            assert_eq!(actual, expected, "{declaration} {mode:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
