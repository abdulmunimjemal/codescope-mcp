import fsx from './mod';
type Getter<T> = () => T;
declare function watch<T extends Array<unknown>>(sources: { [K in keyof T]: Getter<T[K]> }, effect: (values: T) => void): void;
declare function watch<T>(source: Getter<T>, effect: (value: T) => void): void;
declare const range: Getter<{ start: number; end: number }>;
watch(() => range(), (value) => { value.start + value.end; });
watch([() => range(), () => 'x'], (vs) => { vs.length; });

declare function auto(a: Element, b: HTMLElement, c: () => void, o?: { layoutShift?: boolean }): () => void;
type Args = [a: Element, b: HTMLElement, c: () => void];
export const mounted = (...args: Args) => auto(...args, { layoutShift: true });

const storage = Math.random() > 1 ? localStorage : { getItem: () => null };
storage.getItem('x');

declare const sel: HTMLElement | SVGElement;
const options = sel.querySelectorAll('option');
options[0].getAttribute('value');
options[0].value;

export const p = new Proxy(getComputedStyle(document.body), {
  get(target, property) {
    const value = Reflect.get(target, property, target);
    return typeof value === 'function' ? value.bind(target) : value;
  },
});

enum Perm { A = 'a.b', B = 'b.c' }
Object.values(Perm).map((x) => x.split('.')[0].length);
for (const x of Object.values(Perm)) x.split('.');

Intl.Collator.prototype.compare;
fsx.inner.deep();

type Ctor<T, A extends any[]> = { new (...a: A): T };
declare class Base { base(): void }
declare class Sync extends Base { constructor(x: number); setAcks(): void }
declare function make<T extends Base, A extends any[]>(S: Ctor<T, A>): { sut: T; n: number };
const { sut } = make(Sync);
sut.setAcks();

declare const StaticBase: { new (...a: any[]): { on(e: string): void; off(e: string): void } } & typeof Base;
declare class Static extends StaticBase { stat(): void }
declare class Canvas extends Static { canv(): void }
declare const cv: Canvas;
cv.on('x'); cv.off('x'); cv.base(); cv.stat();
