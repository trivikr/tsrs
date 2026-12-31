// Not Go tests. Go runs these requests on its dispatch loop; tsrs only captures their language service or snapshot
// there (`register_async_request_handler`), so other messages are handled while they run.

use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tsrs_core::context::Context;
use tsrs_lsproto as lsproto;
use tsrs_lsproto::{ErrorCode, ResponseMessage};

use crate::lsptestutil::{
    CloseClient, LSPClient, PendingResponse, acknowledge_registrations, new_lsp_client,
    test_server_options,
};

const TEXT: &str = "export function target() {}\ntarget();\n";

fn uri() -> lsproto::DocumentUri {
    lsproto::DocumentUri::from("file:///home/projects/index.ts")
}

fn start(text: &str) -> (Arc<LSPClient>, CloseClient) {
    let files = [("/home/projects/tsconfig.json", "{}"), ("/home/projects/index.ts", text)];
    let (client, close_client) = new_lsp_client(
        test_server_options("/home/projects", &files),
        Some(acknowledge_registrations()),
    );
    let (msg, _) =
        client.send_request(lsproto::INITIALIZE_INFO, lsproto::InitializeParams::default());
    assert!(msg.error.is_none(), "{:?}", msg.error);
    client.send_notification(lsproto::INITIALIZED_INFO, lsproto::InitializedParams::default());
    client.server.init_complete().wait();
    client.send_notification(
        lsproto::TEXT_DOCUMENT_DID_OPEN_INFO,
        lsproto::DidOpenTextDocumentParams {
            text_document: lsproto::TextDocumentItem {
                uri: uri(),
                language_id: lsproto::LanguageKind::TYPE_SCRIPT,
                version: 1,
                text: text.to_string(),
            },
        },
    );
    (client, close_client)
}

fn close(client: &LSPClient, close_client: CloseClient) {
    close_client.close().unwrap();
    assert_eq!(client.unexpected_responses.load(Ordering::SeqCst), 0, "a second response");
}

// Runs `f` while this thread holds every query checker of the project, so a request that needs one cannot finish.
fn while_checkers_are_held(client: &LSPClient, f: impl FnOnce()) {
    let ctx = Context::background();
    let ls = client.server.session().get_language_service(&ctx, &uri()).unwrap();
    let checkers = [(); 3].map(|()| ls.get_program().get_type_checker(&ctx));
    f();
    drop(checkers);
}

fn resolve_lens(client: &LSPClient, position: i32) -> PendingResponse {
    let position_in_line = u32::try_from(position).unwrap();
    let start = lsproto::Position { line: 0, character: position_in_line };
    client.start_request(
        &lsproto::CODE_LENS_RESOLVE_INFO,
        lsproto::CodeLens {
            range: lsproto::Range { start, end: start },
            data: Some(lsproto::CodeLensData {
                kind: lsproto::CodeLensKind::REFERENCES,
                uri: uri(),
                position,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
}

fn lens_title(msg: &ResponseMessage) -> String {
    assert!(msg.error.is_none(), "{:?}", msg.error);
    let lens = lsproto::CODE_LENS_RESOLVE_INFO.unmarshal_result(msg.result.as_ref()).unwrap();
    lens.command.unwrap().title
}

fn is_canceled(msg: &ResponseMessage) -> bool {
    msg.error.as_ref().is_some_and(|err| err.code == ErrorCode::REQUEST_CANCELLED.0)
}

// Needs no checker.
fn folding_ranges(client: &LSPClient) {
    let mut params = lsproto::FoldingRangeParams::default();
    params.text_document.uri = uri();
    let (msg, _) = client.send_request(lsproto::TEXT_DOCUMENT_FOLDING_RANGE_INFO, params);
    assert!(msg.error.is_none(), "{:?}", msg.error);
}

#[test]
fn unfinished_requests_do_not_hold_up_others() {
    let (client, close_client) = start(TEXT);
    let mut pending = Vec::new();
    while_checkers_are_held(&client, || {
        let position = lsproto::Position { line: 0, character: 16 };
        let item = lsproto::CallHierarchyItem {
            uri: uri(),
            selection_range: lsproto::Range { start: position, end: position },
            ..Default::default()
        };
        pending.push(resolve_lens(&client, 16));
        let mut rename = lsproto::RenameParams::default();
        rename.text_document.uri = uri();
        rename.position = position;
        rename.new_name = "renamed".to_string();
        pending.push(client.start_request(&lsproto::TEXT_DOCUMENT_RENAME_INFO, rename));
        let mut incoming = lsproto::CallHierarchyIncomingCallsParams::default();
        incoming.item = item.clone();
        pending.push(client.start_request(&lsproto::CALL_HIERARCHY_INCOMING_CALLS_INFO, incoming));
        let outgoing = lsproto::CallHierarchyOutgoingCallsParams { item, ..Default::default() };
        pending.push(client.start_request(&lsproto::CALL_HIERARCHY_OUTGOING_CALLS_INFO, outgoing));
        pending.push(client.start_request(
            &lsproto::WORKSPACE_WILL_RENAME_FILES_INFO,
            lsproto::RenameFilesParams {
                files: vec![lsproto::FileRename {
                    old_uri: uri(),
                    new_uri: lsproto::DocumentUri::from("file:///home/projects/renamed.ts"),
                }],
            },
        ));
        pending.push(client.start_request(
            &lsproto::COMPLETION_ITEM_RESOLVE_INFO,
            lsproto::CompletionItem {
                label: "target".to_string(),
                data: Some(lsproto::CompletionItemData {
                    file_name: "/home/projects/index.ts".to_string(),
                    position: 28,
                    name: "target".to_string(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ));
        folding_ranges(&client);
        assert!(!pending.iter().any(PendingResponse::answered));
    });
    for response in &pending {
        let msg = response.wait();
        assert!(msg.error.is_none(), "{:?}", msg.error);
    }
    close(&client, close_client);
}

#[test]
fn an_edit_does_not_change_what_an_earlier_request_sees() {
    let (client, close_client) = start(TEXT);
    let mut before = Vec::new();
    while_checkers_are_held(&client, || {
        // The second one waits for the first.
        before.extend([resolve_lens(&client, 16), resolve_lens(&client, 16)]);
        client.send_notification(
            lsproto::TEXT_DOCUMENT_DID_CHANGE_INFO,
            lsproto::DidChangeTextDocumentParams {
                text_document: lsproto::VersionedTextDocumentIdentifier { uri: uri(), version: 2 },
                content_changes: vec![lsproto::TextDocumentContentChangePartialOrWholeDocument {
                    whole_document: Some(lsproto::TextDocumentContentChangeWholeDocument {
                        text: format!("{TEXT}target();\n"),
                    }),
                    ..Default::default()
                }],
            },
        );
        // Takes a snapshot with the edit.
        folding_ranges(&client);
    });
    for response in &before {
        assert_eq!(lens_title(&response.wait()), "1 reference");
    }
    assert_eq!(lens_title(&resolve_lens(&client, 16).wait()), "2 references");
    close(&client, close_client);
}

#[test]
fn waiting_requests_can_be_canceled() {
    let (client, close_client) = start(TEXT);
    let mut lenses = Vec::new();
    while_checkers_are_held(&client, || {
        lenses.extend([(); 3].map(|()| resolve_lens(&client, 16)));
        // The dispatch loop has started the lenses once it answers this.
        folding_ranges(&client);
        for lens in &lenses[..2] {
            client.send_notification(
                lsproto::CANCEL_REQUEST_INFO,
                lsproto::CancelParams { id: lens.id.clone() },
            );
        }
        // Read after the cancellations.
        folding_ranges(&client);
    });
    assert!(is_canceled(&lenses[0].wait()), "the lens that waits for a checker");
    assert!(is_canceled(&lenses[1].wait()), "a lens that waits for the first one");
    assert_eq!(lens_title(&lenses[2].wait()), "1 reference");
    close(&client, close_client);
}

#[test]
fn shutdown_cancels_unfinished_requests() {
    let (client, close_client) = start(TEXT);
    let mut lenses = Vec::new();
    while_checkers_are_held(&client, || {
        lenses.extend([(); 3].map(|()| resolve_lens(&client, 16)));
        // The dispatch loop has started the lenses once it answers this.
        folding_ranges(&client);
        let msg = client.send_shutdown();
        assert!(msg.error.is_none(), "{:?}", msg.error);
    });
    for lens in &lenses {
        let msg = lens.wait();
        assert!(is_canceled(&msg), "{:?}", msg.error);
    }
    close(&client, close_client);
}

// Outgoing calls take a second checker while they hold one. As many at once as the project has query checkers would
// wait for each other forever.
#[test]
fn outgoing_calls_do_not_wait_for_each_other() {
    let mut text = "class C {\n".to_string();
    for i in 0..100 {
        writeln!(text, "  #m{i}() {{}}").unwrap();
    }
    text.push_str("  caller() {\n");
    for i in 0..100 {
        writeln!(text, "    this.#m{i}();").unwrap();
    }
    text.push_str("  }\n}\n");
    let (client, close_client) = start(&text);
    let start = lsproto::Position { line: 101, character: 2 };
    let mut params = lsproto::CallHierarchyOutgoingCallsParams::default();
    params.item.uri = uri();
    params.item.selection_range = lsproto::Range { start, end: start };
    let info = lsproto::CALL_HIERARCHY_OUTGOING_CALLS_INFO;
    let pending = [(); 60].map(|()| client.start_request(&info, params.clone()));
    for response in &pending {
        let msg = response.wait();
        assert!(msg.error.is_none(), "{:?}", msg.error);
        let calls = info.unmarshal_result(msg.result.as_ref()).unwrap();
        assert_eq!(calls.call_hierarchy_outgoing_calls.unwrap().len(), 100);
    }
    close(&client, close_client);
}
