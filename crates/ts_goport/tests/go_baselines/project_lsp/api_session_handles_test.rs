//! Port of Go `internal/api/nodehandle_test.go` and
//! `internal/api/projecthandle_test.go`: a node handle names one parsed
//! source file, and a project handle one lifetime of a project.

use ts_goport::api::{
    self, CreateSnapshotParams, CreateSnapshotResponse, GetSourceFileNamesParams, Method,
    NodeHandle, SnapshotRequestChangesParams,
};
use ts_goport::frontend::json_ext::JsonValue;
use ts_goport::project;

use super::api_session_symbolresponse_test::parse_and_bind;
use super::api_util::{error_contains, nil_error, no_lib, program_params};
use super::projecttestutil::{self, files};
use super::util::bg;

/// Go `handleCreateSnapshot` with one created program of /index.ts.
fn create_program(session: &api::Session) -> CreateSnapshotResponse {
    nil_error(session.handle_create_snapshot(
        &bg(),
        &CreateSnapshotParams {
            snapshot_request_changes_params: SnapshotRequestChangesParams {
                create_programs: Some(vec![Some(program_params(&["/index.ts"], no_lib()))]),
                ..Default::default()
            },
            ..Default::default()
        },
    ))
}

child_test! {
    // Go: nodehandle_test.go:16 TestNodeHandlesIdentifyExactSourceFiles
    // PORT: Go also calls GetSourceFileByNodeID from 8 goroutines. A program
    // stays on its thread here.
    fn node_handles_identify_exact_source_files() {
        const TEXT: &str = "export const x = 1;";
        let (project_session, _) = projecttestutil::setup(files(&[("/index.ts", TEXT)]));
        let session = api::new_lsp_session(project_session.clone(), None);
        let response = create_program(&session);
        let sd = nil_error(session.get_snapshot_data(response.snapshot));
        let program = nil_error(sd.get_program(response.projects[0].handle));
        let file = program.get_source_files()[0].root;
        let node = file.statements().get(0);
        let id = api::source_file_node_id(file);
        assert_eq!(program.get_source_file_by_node_id(id), file);
        let table = api::encoder::get_node_index_table(file);
        let resolve = |handle: String| sd.resolve_node_handle(&program, &NodeHandle(handle));
        assert_eq!(nil_error(resolve(format!("{}.#{id}", table.get_index(node)))), node);

        // Equal text and path do not make a separately parsed AST part of this program.
        let separate = parse_and_bind("/index.ts", TEXT);
        error_contains(
            resolve(format!("1.#{}", api::source_file_node_id(separate.root))),
            "could not be resolved",
        );

        assert_eq!(nil_error(resolve(format!("1.#{id}"))), file);
        let response_handle = api::node_handle_from(node).0;
        let kind = node.kind().0;
        assert_eq!(
            response_handle,
            format!("{}.{kind}.#{id}./index.ts", table.get_index(node))
        );

        for handle in [
            response_handle,
            format!("1.{kind}.#{id}"),
            format!("1.{}./index.ts", file.kind().0),
            "1.#0".to_string(),
            "1.#x".to_string(),
            "x.#1".to_string(),
            "1.1".to_string(),
            "1.#18446744073709551616".to_string(),
            format!("0.#{id}"),
            format!("4294967295.#{id}"),
        ] {
            assert!(resolve(handle.clone()).is_err(), "unexpectedly resolved {handle:?}");
        }
        session.close();
        project_session.close();
    }
}

// Go: projecthandle_test.go:13 TestProjectHandles
#[test]
fn project_handles() {
    let decode = |project: &str| {
        let params = format!(r#"{{"snapshot":1,"project":{project}}}"#);
        let params = JsonValue(params.into_bytes());
        api::unmarshal_payload(&Method::GET_SOURCE_FILE_NAMES.0, &params)
    };
    let decoded = nil_error(decode("42")).expect("the params");
    let decoded = decoded
        .downcast_ref::<GetSourceFileNamesParams>()
        .expect("their type");
    assert_eq!(decoded.project, project::Handle(42));

    for value in [r##""#42""##, r#""/full/tsconfig.json""#] {
        assert!(decode(value).is_err());
    }
}

child_test! {
    // Go: projecthandle_test.go:26 TestProjectHandlesAreScopedToSnapshots
    fn project_handles_are_scoped_to_snapshots() {
        let (project_session, _) =
            projecttestutil::setup(files(&[("/index.ts", "export const x = 1;")]));
        let session = api::new_lsp_session(project_session.clone(), None);

        let first = create_program(&session);
        let second = create_program(&session);
        assert_eq!(first.projects[0].id, second.projects[0].id);
        assert_ne!(first.projects[0].handle, second.projects[0].handle);

        let names = |snapshot, project| {
            let params = GetSourceFileNamesParams { snapshot, project };
            session.handle_get_source_file_names(&bg(), &params)
        };
        for response in [&first, &second] {
            nil_error(names(response.snapshot, response.projects[0].handle));
        }
        error_contains(names(second.snapshot, first.projects[0].handle), "not found");
        session.close();
        project_session.close();
    }
}
