//! Port-only tests of the two answers about names that a checker keeps: the
//! target of an alias (`Checker::kept_alias_target`) and the module of an
//! import specifier (`Checker::resolved_specifiers`). Go searches again each
//! time, so a kept answer must be the one that a new search gives. The
//! expected texts are Go's LSP `textDocument/diagnostic` answers (pin
//! 3e9236361fa9).

use ts_goport::locale::Locale;
use ts_goport::program::ls_program;

use super::projecttestutil::{self, files};
use super::util::*;

const CONFIG: &str = r#"{"compilerOptions":{"module":"commonjs","strict":true,"noEmit":true,"noLib":true,"types":[]},"files":["a.ts"]}"#;

/// The errors and suggestions of the files, checked one after the other.
fn diagnostics(texts: &[(&str, &str)]) -> Vec<String> {
    let mut all = vec![("/src/tsconfig.json", CONFIG)];
    all.extend_from_slice(texts);
    let (session, _) = projecttestutil::setup(files(&all));
    for (name, text) in texts {
        open(&session, &format!("file://{name}"), text);
    }
    let p = program(&session, "file:///src/a.ts");
    let ctx = projecttestutil::with_request_id(&bg());
    let locale = Locale::default();
    let mut found = Vec::new();
    for (name, _) in texts {
        let file = p.get_source_file(name).expect(name).root;
        let mut list = ls_program::get_semantic_diagnostics(&p, &ctx, file);
        list.extend(ls_program::get_suggestion_diagnostics(&p, &ctx, file));
        for d in list {
            found.push(format!("{name}({}): {}", d.pos(), d.localize(&locale)));
        }
    }
    found
}

child_test! {
    /// The first search for `X` of `"./m"` runs while the members of `Src`
    /// are half made, so it finds only the interface and not the property.
    fn alias_target_found_in_half_made_members_is_not_kept() {
        let a = "import v = require(\"./m\");\nexport const n: number = v.X;\n";
        let m = r#"import "./a";
import { X } from "./m";
type Sel = X extends { q: number } ? { p: "pp" } : { p: "zz" };
declare const o: Sel;
interface Src {
  /** @deprecated */
  X: number;
  [o.p]: string;
}
type ReadOnly<T> = { readonly [P in keyof T]: T[P] };
declare const v: ReadOnly<Src>;
interface v { i: 1 }
declare namespace v {
  export interface X { q: number }
}
export = v;
"#;
        assert_eq!(
            diagnostics(&[("/src/a.ts", a), ("/src/m.ts", m)]),
            ["/src/a.ts(54): 'X' is deprecated.", "/src/m.ts(23): 'X' is deprecated."],
        );
    }
}

child_test! {
    /// The static member `[k]` of the class merges with the export `N` after
    /// the first search for `N`. The new symbol is not deprecated.
    fn alias_target_is_not_kept_after_a_late_merge() {
        let a = r#"declare const k: "N";
export { N as Q };
/** @deprecated */ export interface N { q: 1 }
export * as a from "./a";
import { a } from "./a";
a.N;
import { Q as R } from "./a";
export let r: R;
declare module "./a" { export class a { static [k]: string } }
"#;
        assert_eq!(diagnostics(&[("/src/a.ts", a)]), ["/src/a.ts(188): 'N' is deprecated."]);
    }
}

child_test! {
    /// The augmentation merges `"./m"` with its own export `a`. The module of
    /// the specifier is the symbol of the first merge, for each name.
    fn module_of_a_specifier_is_merged_once() {
        let a = r#"import { a, Y } from "./m";
declare module "./m" { namespace a { export interface Y { x: 1 } } }
export let y: Y, z: a.Y;
"#;
        assert_eq!(
            diagnostics(&[("/src/a.ts", a), ("/src/m.ts", "export * as a from \"./m\";\n")]),
            ["/src/a.ts(12): Module '\"./m\"' has no exported member 'Y'."],
        );
    }
}
