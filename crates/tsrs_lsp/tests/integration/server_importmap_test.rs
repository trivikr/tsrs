// tsrs-only: a checker keeps the direct imports map of its program between requests (import_tracker.rs). Every change
// to the program has to make the next search see the new imports.

use std::sync::Arc;

use tsrs_core::json;
use tsrs_lsproto as lsproto;
use tsrs_vfs::FS;

use crate::lsptestutil::{
    LSPClient, acknowledge_registrations, new_lsp_client, test_server_options,
};

const TSCONFIG: &str = r#"{"compilerOptions":{"noLib":true,"module":"esnext","moduleResolution":"bundler","paths":{"@alias":["./other.ts"]}},"include":["*.ts"]}"#;

fn uri(file: &str) -> String {
    format!("file:///home/project/{file}")
}

struct Project {
    client: Arc<LSPClient>,
    fs: Arc<dyn FS>,
    version: i32,
}

impl Project {
    fn open(&self, file: &str, text: &str) {
        self.client.send_notification(
            lsproto::TEXT_DOCUMENT_DID_OPEN_INFO,
            lsproto::DidOpenTextDocumentParams {
                text_document: lsproto::TextDocumentItem {
                    uri: lsproto::DocumentUri(uri(file)),
                    language_id: lsproto::LanguageKind::TYPE_SCRIPT,
                    version: 1,
                    text: text.to_string(),
                },
            },
        );
    }

    fn edit(&mut self, file: &str, text: &str) {
        self.version += 1;
        self.client.send_notification(
            lsproto::TEXT_DOCUMENT_DID_CHANGE_INFO,
            lsproto::DidChangeTextDocumentParams {
                text_document: lsproto::VersionedTextDocumentIdentifier {
                    uri: lsproto::DocumentUri(uri(file)),
                    version: self.version,
                },
                content_changes: vec![lsproto::TextDocumentContentChangePartialOrWholeDocument {
                    whole_document: Some(lsproto::TextDocumentContentChangeWholeDocument {
                        text: text.to_string(),
                    }),
                    ..Default::default()
                }],
            },
        );
    }

    // Writes `file` on disk, or removes it, and reports the change.
    fn on_disk(&self, file: &str, text: Option<&str>, type_: lsproto::FileChangeType) {
        let path = format!("/home/project/{file}");
        match text {
            Some(text) => self.fs.write_file(&path, text).unwrap(),
            None => self.fs.remove(&path).unwrap(),
        }
        self.client.send_notification(
            lsproto::WORKSPACE_DID_CHANGE_WATCHED_FILES_INFO,
            lsproto::DidChangeWatchedFilesParams {
                changes: vec![lsproto::FileEvent { uri: lsproto::DocumentUri(uri(file)), type_ }],
            },
        );
    }

    // Asserts that `value` of lib.ts is referenced in `expected`, three times: every search after the first can use a
    // kept map.
    #[track_caller]
    fn assert_references(&self, expected: &[&str]) {
        let params = format!(
            r#"{{"textDocument":{{"uri":"{}"}},"position":{{"line":0,"character":14}},"context":{{"includeDeclaration":true}}}}"#,
            uri("lib.ts")
        );
        for _ in 0..3 {
            let response =
                self.client.send_raw_request(lsproto::Method::TEXT_DOCUMENT_REFERENCES, &params);
            assert!(response.error.is_none(), "{:?}", response.error);
            let result = json::marshal(&response.result.unwrap()).unwrap();
            let mut files: Vec<&str> = result
                .split("file:///home/project/")
                .skip(1)
                .map(|rest| &rest[..rest.find('"').unwrap()])
                .collect();
            files.sort_unstable();
            files.dedup();
            assert_eq!(files, expected, "{result}");
        }
    }
}

#[test]
fn searches_see_the_imports_of_the_current_program() {
    const LIB: &str = "export const value = 1;\n";
    const USES_LIB: &str = "import { value } from \"./lib\";\nvalue;\n";
    const USES_OTHER: &str = "import { value } from \"./other\";\nvalue;\n";
    const USES_ALIAS: &str = "import { value } from \"@alias\";\nvalue;\n";
    let options = test_server_options(
        "/home/project",
        &[
            ("/home/project/tsconfig.json", TSCONFIG),
            ("/home/project/lib.ts", LIB),
            ("/home/project/other.ts", "export const value = 2;\n"),
            ("/home/project/a.ts", USES_LIB),
            ("/home/project/b.ts", "export {};\n"),
        ],
    );
    let fs = Arc::clone(options.fs.as_ref().unwrap());
    let (client, close_client) = new_lsp_client(options, Some(acknowledge_registrations()));
    let (msg, _) = client.send_request(
        lsproto::INITIALIZE_INFO,
        lsproto::InitializeParams {
            root_uri: lsproto::DocumentUriOrNull {
                document_uri: Some(lsproto::DocumentUri::from("file:///home/project")),
            },
            ..Default::default()
        },
    );
    assert!(msg.error.is_none(), "{:?}", msg.error);
    client.send_notification(lsproto::INITIALIZED_INFO, lsproto::InitializedParams::default());
    client.server.init_complete().wait();
    let mut project = Project { client, fs, version: 1 };
    project.open("lib.ts", LIB);
    project.open("a.ts", USES_LIB);
    project.open("b.ts", "export {};\n");
    project.assert_references(&["a.ts", "lib.ts"]);

    // An edit adds, retargets and removes an import.
    project.edit("b.ts", USES_LIB);
    project.assert_references(&["a.ts", "b.ts", "lib.ts"]);
    project.edit("a.ts", USES_OTHER);
    project.assert_references(&["b.ts", "lib.ts"]);
    project.edit("b.ts", "export {};\n");
    project.assert_references(&["lib.ts"]);

    // A file that imports lib.ts appears and goes away.
    project.on_disk("c.ts", Some(USES_LIB), lsproto::FileChangeType::CREATED);
    project.assert_references(&["c.ts", "lib.ts"]);
    project.on_disk("c.ts", None, lsproto::FileChangeType::DELETED);
    project.assert_references(&["lib.ts"]);

    // The configuration retargets an import that no edit touches.
    project.edit("a.ts", USES_ALIAS);
    project.assert_references(&["lib.ts"]);
    let to_lib = TSCONFIG.replace("./other.ts", "./lib.ts");
    project.on_disk("tsconfig.json", Some(&to_lib), lsproto::FileChangeType::CHANGED);
    project.assert_references(&["a.ts", "lib.ts"]);
    project.on_disk("tsconfig.json", Some(TSCONFIG), lsproto::FileChangeType::CHANGED);
    project.assert_references(&["lib.ts"]);

    close_client.close().unwrap();
}
