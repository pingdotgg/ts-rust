//! Port of Go `internal/api/session_program_test.go`.

use std::rc::Rc;

use ts_goport::api::{
    self, CreateSnapshotParams, DocumentIdentifier, GetCurrentLanguageServerSnapshotParams,
    GetProjectDiagnosticsParams, GetSourceFileParams, ProgramStatisticsResponse,
    SelectedFilesEmitParams, SnapshotRequestChangesParams,
};
use ts_goport::emitter::emitter::EmitOnly;
use ts_goport::lsp::lsproto;
use ts_goport::project;

use super::api_util::{error_contains, nil_error, no_lib, program_params, snapshot_of};
use super::projecttestutil::{self, TypingsInstallerOptions, files};
use super::util::{bg, uri};
use crate::support::contentmappertest;

child_test! {
    // Go: session_program_test.go:15 TestProgramSourceFileIncludesSupplementalFile
    fn program_source_file_includes_supplemental_file() {
        const SUPPLEMENTAL_FILE_NAME: &str = "/home/project/app.box.0.ts";
        const MAIN: &str = "const value: number = supplementalValue;";
        let mapper = contentmappertest::package_json(contentmappertest::SUPPLEMENTAL_MAPPER);
        let (mut init, _) = projecttestutil::get_session_init_options(
            files(&[
                (
                    "/home/project/tsconfig.json",
                    r#"{"compilerOptions":{"noLib":true},"files":["app.box","main.ts","missing.ts"],"contentMappers":[{"package":"mapper","extensions":[".box"]}]}"#,
                ),
                ("/home/project/node_modules/mapper/package.json", &mapper),
                ("/home/project/app.box", "declare const supplementalValue: number;"),
                ("/home/project/main.ts", MAIN),
            ]),
            Some(project::SessionOptions {
                current_directory: "/home/project".to_string(),
                run_external_code: true,
                ..projecttestutil::default_session_options()
            }),
            TypingsInstallerOptions::default(),
        );
        init.spawner = Some(contentmappertest::new_spawner());
        let project_session = project::new_session(&init);
        project_session.did_open_file(
            &bg(),
            &uri("file:///home/project/main.ts"),
            1,
            MAIN,
            &lsproto::LanguageKind::TYPE_SCRIPT,
        );
        let session = api::new_lsp_session(project_session.clone(), None);
        let response = nil_error(session.handle_get_current_language_server_snapshot(
            &bg(),
            &GetCurrentLanguageServerSnapshotParams::default(),
        ));
        assert!(
            snapshot_of(&session, response.snapshot)
                .get_file(SUPPLEMENTAL_FILE_NAME)
                .is_none()
        );
        let source_file = nil_error(session.handle_get_source_file(
            &bg(),
            &GetSourceFileParams {
                snapshot: response.snapshot,
                project: response.projects[0].handle,
                file: DocumentIdentifier {
                    file_name: SUPPLEMENTAL_FILE_NAME.to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        assert!(source_file.is_some());
        session.close();
        project_session.close();
    }
}

child_test! {
    // Go: session_program_test.go:50 TestProgramStatisticsUseAPIChecker
    fn program_statistics_use_api_checker() {
        const FILE_NAME: &str = "/home/projects/p/index.ts";
        let (project_session, _) =
            projecttestutil::setup(files(&[(FILE_NAME, "export const value = 1;")]));
        let session = api::new_lsp_session(project_session.clone(), None);
        let response = nil_error(session.handle_create_snapshot(
            &bg(),
            &CreateSnapshotParams {
                snapshot_request_changes_params: SnapshotRequestChangesParams {
                    create_programs: Some(vec![Some(program_params(&[FILE_NAME], no_lib()))]),
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        let params = GetProjectDiagnosticsParams {
            snapshot: response.snapshot,
            project: response.projects[0].handle,
        };
        let setup = nil_error(session.setup_checker(&bg(), params.snapshot, params.project));
        let file = Rc::clone(&setup.program).get_source_file(FILE_NAME).expect("the file");
        setup.checker.borrow_mut().get_type_at_location(file.root.statements().get(0));
        let expected = {
            let c = setup.checker.borrow();
            let file_symbols = file.file_bind.get().expect("a bound file").symbol_count;
            ProgramStatisticsResponse {
                node_count: file.node_count as isize,
                identifier_count: file.identifier_count as isize,
                symbol_count: file_symbols as isize + c.symbol_count as isize,
                type_count: c.type_count,
                instantiation_count: c.total_instantiation_count,
                relation_cache_sizes: c.get_relation_cache_sizes(),
            }
        };
        assert!(expected.symbol_count > 0 && expected.type_count > 0);
        drop(setup);

        assert_eq!(nil_error(session.handle_get_program_statistics(&bg(), &params)), expected);
        error_contains(
            session.handle_get_program_statistics(
                &bg(),
                &GetProjectDiagnosticsParams {
                    snapshot: response.snapshot,
                    project: project::Handle(999_999),
                },
            ),
            "not found",
        );
        session.close();
        project_session.close();
    }
}

child_test! {
    // PORT: no Go test. The API crawl of the compiler cases found it: Go emits a file each time that
    // the client names it, and the emit pool had one part for each file.
    fn selected_files_emit_takes_a_file_twice() {
        const FILE_NAME: &str = "/home/projects/p/index.ts";
        let (project_session, _) =
            projecttestutil::setup(files(&[(FILE_NAME, "export const value = [1].length;")]));
        let session = api::new_lsp_session(project_session.clone(), None);
        let response = nil_error(session.handle_create_snapshot(
            &bg(),
            &CreateSnapshotParams {
                snapshot_request_changes_params: SnapshotRequestChangesParams {
                    create_programs: Some(vec![Some(program_params(&[FILE_NAME], no_lib()))]),
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        let file = DocumentIdentifier {
            file_name: FILE_NAME.to_string(),
            ..Default::default()
        };
        let output = nil_error(session.handle_selected_files_emit(
            &bg(),
            &SelectedFilesEmitParams {
                snapshot: response.snapshot,
                project: response.projects[0].handle,
                files: Some(vec![file.clone(), file]),
            },
            EmitOnly::Dts,
        ));
        let names: Vec<_> = output.output_files.iter().map(|file| &file.file_name).collect();
        assert_eq!(names, ["/home/projects/p/index.d.ts"; 2]);
        session.close();
        project_session.close();
    }
}
