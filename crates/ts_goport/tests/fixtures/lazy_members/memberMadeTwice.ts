// @strict: true
// @noEmit: true
// The type of the index signature asks for the members of Derived. So the work
// that makes `d` of Derived from the base makes `d` of Derived.
interface Base<A> { [key: string]: A extends Base<infer U> ? U : never; d: A; }
interface Derived extends Base<Derived> { own: number; }
declare const derived: Derived;
const member: string = derived.d;

type MemberOf<T> = T extends { d: infer U } ? U : never;
interface Numbers<A> { [key: number]: MemberOf<A>; d: string; }
interface Circular extends Numbers<Circular> { own: number; }
declare const circular: Circular;
const other: number = circular.d;
const element: number = circular[1];
