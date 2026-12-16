//! Short forms of the Go expressions that the `internal/api` session tests
//! repeat (`api_session_*_test`, `api_server_test`). No Go file: each helper
//! is one Go expression (named in its comment).

use std::rc::Rc;

use ts_goport::api::{
    self, CreateSnapshotProgramParams, CreateSnapshotResponse, DocumentIdentifier, NodeHandle,
    SnapshotID,
};
use ts_goport::frontend::compiler::NewProgram;
use ts_goport::gostd::GoError;
use ts_goport::options::{CompilerOptions, Tristate};
use ts_goport::project;

/// Go `assert.NilError(t, err)` on a result.
pub fn nil_error<T>(result: Result<T, GoError>) -> T {
    result.unwrap_or_else(|err| panic!("unexpected error: {}", err.error()))
}

/// Go `assert.ErrorContains(t, err, want)`.
pub fn error_contains<T>(result: Result<T, GoError>, want: &str) {
    match result {
        Ok(_) => panic!("expected an error containing {want:?}, got nil"),
        Err(err) => assert!(
            err.error().contains(want),
            "expected an error containing {want:?}, got {:?}",
            err.error()
        ),
    }
}

/// Go `DocumentIdentifier{FileName: name}`.
pub fn doc(name: &str) -> DocumentIdentifier {
    DocumentIdentifier {
        file_name: name.to_string(),
        ..Default::default()
    }
}

/// Go `core.CompilerOptions{NoLib: core.TSTrue}`.
pub fn no_lib() -> CompilerOptions {
    CompilerOptions {
        no_lib: Tristate::True,
        ..Default::default()
    }
}

/// Go `&CreateSnapshotProgramParams{RootFiles: {{FileName: name}...}, CompilerOptions: options}`.
pub fn program_params(
    names: &[&str],
    compiler_options: CompilerOptions,
) -> CreateSnapshotProgramParams {
    CreateSnapshotProgramParams {
        root_files: names.iter().map(|name| doc(name)).collect(),
        compiler_options,
        compiler_options_input: None,
        options: None,
    }
}

/// Go `session.snapshots[id].snapshot`.
pub fn snapshot_of(session: &api::Session, id: SnapshotID) -> Rc<project::Snapshot> {
    session
        .snapshots
        .borrow()
        .get(&id)
        .unwrap_or_else(|| panic!("no snapshot {}", id.0))
        .snapshot
        .clone()
}

/// Go `snapshot.ProjectCollection.GetProject(project.ID(id)).GetProgram()`.
pub fn project_program(snapshot: &project::Snapshot, id: &str) -> Rc<NewProgram> {
    snapshot
        .project_collection
        .get_project(&project::ID(id.to_string()))
        .unwrap_or_else(|| panic!("no project {id}"))
        .borrow()
        .get_program()
        .unwrap_or_else(|| panic!("project {id} has no program"))
}

/// The request form `index.#sourceFileID` of the node handle
/// `index.kind.#sourceFileID.path` of a response, as the client makes it.
pub fn request_handle(handle: &NodeHandle) -> NodeHandle {
    let mut parts = handle.0.splitn(4, '.');
    let (index, file) = (parts.next(), parts.nth(1));
    NodeHandle(format!("{}.{}", index.unwrap(), file.expect("a file ID")))
}

/// Go `snapshot.ProjectCollection.GetProject(id).Handle()`.
pub fn project_handle(
    session: &api::Session,
    snapshot: SnapshotID,
    id: &project::ID,
) -> project::Handle {
    let snapshot = snapshot_of(session, snapshot);
    let project = snapshot.project_collection.get_project(id);
    let handle = project
        .unwrap_or_else(|| panic!("no project {}", id.0))
        .borrow()
        .handle();
    handle
}

/// The handle of the first program that the request made (Go
/// `response.Operation.CreatedPrograms[0].AsID()`).
pub fn created_program(
    session: &api::Session,
    response: &CreateSnapshotResponse,
) -> project::Handle {
    let operation = response.operation.as_ref().expect("an operation");
    let created = operation
        .created_programs
        .as_ref()
        .expect("created programs");
    project_handle(session, response.snapshot, &created[0].as_id())
}
