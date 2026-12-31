type SelectEvent<T> = CustomEvent<{ originalEvent: PointerEvent | KeyboardEvent; value?: T }>;
declare function dispatch<E extends CustomEvent, O extends Event>(name: string, handler: ((event: E) => void) | undefined, detail: { originalEvent: O } & (E extends CustomEvent<infer D> ? D : never)): void;
export function sel<T>(originalEvent: KeyboardEvent, v: T) {
  dispatch('x', (ev: SelectEvent<T>) => { ev.detail; }, { originalEvent, value: v });
}
type Ctor<T, A extends any[]> = { new (...a: A): T };
class Base { constructor(protected a: number, protected b: string) {} base() {} }
class Sync extends Base { setAcks() {} }
const make = <T extends Base>(S: Ctor<T, [number, string]>, o: Partial<{ x: 1 }> = {}) => ({ sut: new S(1, 'x'), o });
const { sut } = make(Sync);
sut.setAcks(); sut.base();

declare const StaticBase: { new (...a: any[]): { add(e: string): void } } & { new (): { on(e: string): void } };
declare class Static<E extends object = {}> extends StaticBase { stat(e: E): void }
declare class Selectable<E extends object = {}> extends Static<E> { s(): void }
declare class Canvas extends Selectable { canv(): void }
declare const cv: Canvas;
cv.on('x'); cv.add('x'); cv.stat({}); cv.canv();

interface Ref<T> { value: T }
type Get<T> = T | (() => T);
declare function stored(k: string, d: Get<string>): Ref<string>;
declare function stored(k: string, d: Get<boolean>): Ref<boolean>;
declare function stored<T>(k: string, d: Get<T>): Ref<T>;
type Name = 'a' | 'b';
const names = stored<Name[]>('k', Math.random() > 1 ? ['a'] : ['b']);
names.value.map((x) => x);

interface UA<T> { toMatch(f: (v: T) => boolean): void }
interface UV<T> { toBeTruthy(): T }
declare function until<T extends unknown[]>(r: Ref<T> | (() => T)): UA<T>;
declare function until<T>(r: Ref<T> | (() => T)): UV<T>;
class Client { c() {} }
declare const cl: Ref<Client | undefined>;
until(cl).toBeTruthy();
until(() => new Client()).toBeTruthy().c();

type Route = { id: string };
interface Manual { type: 'link'; href: string }
interface Auto extends Manual { autogenerate: { directory: string } }
declare function link(o: { href: string } & { autogenerate?: undefined }): Manual;
declare function link(o: { href: string } & { autogenerate: { directory: string } }): Auto;
export function from(r: Route, autogenerate: { directory: string }): Auto {
  return link({ href: r.id, autogenerate });
}
export function proxy(orig: typeof getComputedStyle, ...args: Parameters<typeof getComputedStyle>) {
  return new Proxy(orig(...args), {
    get(target, property) {
      const value = Reflect.get(target, property, target);
      return typeof value === 'function' ? value.bind(target) : value;
    },
  });
}
export const load = () => import('./cjs').then((r) => r.default);
declare const box: { el(): HTMLElement | SVGElement };
const sel2 = box.el() as HTMLElement;
sel2.querySelectorAll('option')[0].getAttribute('x');

type Spies = { readonly [K in 'updateAssets' | 'emptyTrash']: { calls: string[] } };
class Disp { d() {} }
class Net extends Disp { n() {} }
type Api<T extends Disp = Disp> = T & Spies;
declare const api: Api<Net>;
api.updateAssets.calls; api.n(); api.d();
declare function test<A>(o: { sent: (a: Api, b: A) => void; b: A }): void;
test({ sent: (a, { id }) => { a.updateAssets.calls; id; }, b: { id: 1 } });
