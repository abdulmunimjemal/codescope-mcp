interface Nd { n: 1 }
interface El extends Nd { e: 2 }
interface L { item(i: number): Nd }
interface LO<T extends Nd> extends L { item(i: number): T }
interface LO<T extends Nd> { more(): T }
declare const a: LO<El>;
a.item(0).e;
interface LP<T extends Nd> extends L { item(i: number): T }
declare const p: LP<El>;
p.item(0).e;
interface LQ<T extends Nd> { more(): T }
interface LQ<T extends Nd> extends L { item(i: number): T }
declare const q: LQ<El>;
q.item(0).e;
export {};
// The compiler accepts every line in this folder.
