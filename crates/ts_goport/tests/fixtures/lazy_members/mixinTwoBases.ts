// @strict: true
// @noEmit: true

// Each call of a mixin makes classes with the same declared members and another base.

function factory<T extends object>(ctor: new () => T) {
    class Base extends ctor { own = 1; }
    class Derived extends Base { last = true; }
    return Derived;
}
class A { a = 1; own = 2; }
class B { b = "b"; }
const DA = factory(A);
const DB = factory(B);
const da = new DA();
const db = new DB();
const n: string = da.a;
const s: number = db.b;
const o: string = da.own;
da.b;
db.a;
const all: { a: string } = da;
