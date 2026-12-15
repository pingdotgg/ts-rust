// @strict: true
// @noEmit: true

type B<T extends unknown[]> = [number, ...T];
interface D<T extends unknown[]> extends B<T> { extra: T }
declare const d: D<[string, boolean]>;
const first: string = d[0];
const second: number = d[1];
const third: number = d[2];
d[3];
const len: 4 = d.length;
const extra: [number] = d.extra;
const other: D<[number]> = d;
