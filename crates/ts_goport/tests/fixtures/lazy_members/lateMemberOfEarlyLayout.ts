// @strict: true
// @noEmit: true
// The type of the late name reads a member of the class. So a layout of the class
// is made while `a` has the getter only, and Go keeps it for the later types.
declare const early: Accessors<"a">;
early.x;
class Accessors<T> {
  x!: T;
  get a(): 1 { return 1; }
  set [early.x](value: 1) { }
}
declare const later: Accessors<"b">;
later.a = 1;

// A type with no mapper and no base has the kept layout too.
const key = "b";
declare var picks: Picks;
class Picks extends (null! as new () => Pick<Picks, any>) {
  readonly [picks.k] = this.b;
  [key]: 1;
}
