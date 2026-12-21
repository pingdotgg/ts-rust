//! Port of Go `internal/project/projecthandle_test.go`.
//!
//! PORT: Go makes each handle with `nextProjectHandle.Add(1)`; the tests
//! here use fixed numbers. `TestConcurrentProjectHandleLookup` has no port:
//! a `ProjectCollection` stays on one thread (`Rc`).

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use ts_goport::frontend::tspath;
use ts_goport::project::{APIState, Handle, ID, Project, ProjectCollection};

fn project(handle: u64) -> Rc<RefCell<Project>> {
    Rc::new(RefCell::new(Project {
        id: ID("/tsconfig.json".to_string()),
        handle: Handle(handle),
        ..Default::default()
    }))
}

/// Go `&ProjectCollection{inferredProject: p}`.
fn collection(inferred_project: Rc<RefCell<Project>>) -> ProjectCollection {
    ProjectCollection {
        to_path: Rc::new(|file_name: &str| tspath::Path::from(file_name.to_string())),
        config_file_registry: None,
        file_default_projects: Default::default(),
        configured_projects: Default::default(),
        synthetic_projects: Default::default(),
        open_files: Default::default(),
        inferred_project: Some(inferred_project),
        api_state: APIState::default(),
        open_configured_projects: OnceCell::new(),
        projects_by_handle: OnceCell::new(),
    }
}

// Go: projecthandle_test.go:9 TestProjectHandleLookup
#[test]
fn project_handle_lookup() {
    let handle = Handle(1);
    let finds = |collection: &ProjectCollection, handle: Handle, p: &Rc<RefCell<Project>>| {
        collection
            .get_project_by_handle(handle)
            .is_some_and(|found| Rc::ptr_eq(&found, p))
    };

    let p = project(handle.0);
    let clone = p.borrow().clone_();
    assert_eq!(clone.borrow().handle(), handle);

    let first = collection(p.clone());
    let mut second = first.clone();
    second.inferred_project = Some(clone.clone());
    assert!(finds(&first, handle, &p));
    assert!(finds(&second, handle, &clone));
    assert!(first.get_project_by_handle(Handle(0)).is_none());

    let mut removed = first.clone();
    removed.inferred_project = None;
    assert!(removed.get_project_by_handle(handle).is_none());

    let recreated = project(2);
    assert_ne!(recreated.borrow().handle(), handle);
    let replacement = collection(recreated.clone());
    assert!(replacement.get_project_by_handle(handle).is_none());
    assert!(finds(&replacement, Handle(2), &recreated));
}
