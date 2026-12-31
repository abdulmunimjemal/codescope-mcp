// Each of these compiles; each was objected to at some time.
import type Whole from 'plain'
import type { Data } from 'whole'
import { Fresh } from 'versioned'
import { both } from 'twofold'

declare const json: { parse(s: string): any }
interface Full { a: string; b: number }

export const read = (s: string): Full => {
  let v: Full
  v = s ? json.parse(s) : { a: '' }
  return v
}
export const cast = (s: string) => (s ? { a: s } : { a: 'x' }) as Full

type Plugin = { (x: number): void; quick: boolean }
const plugin: Plugin = (x) => void x
plugin.quick = true

declare global { var gadget: { on(): void } | undefined }
export const env = globalThis.gadget ?? (globalThis as any)
export type Name = Whole.Loud
export const data = (d: Data) => d
export const fresh = Fresh.next + both.typed

declare namespace page {
  export const tool: { run(): void; kind: typeof import('./lone').kind }
}
page.tool.run()
page.tool.kind.big

type NoFn<T> = T extends Function ? never : T
export function store<T extends object = {}>(fn: () => T | Promise<T>, seed?: null, o?: { quiet: boolean }): { state: T }
export function store<T extends object = {}>(
  fn: (draft: T) => void | T | Promise<void | T> | AsyncIterable<void | T>,
  seed: NoFn<T>,
  o?: { quiet: boolean; seeded: boolean },
): { state: T }
export function store(fn: any, seed?: any, _o?: any): any {
  return { state: seed ?? fn() }
}
export const s1 = store((d) => { d.count = 1 }, { count: 0 }, { quiet: true, seeded: true })
s1.state.count
export const s2 = store(async function* (d: { n: number }) { d.n++; yield }, { n: 0 })
s2.state.n

export function lines(path: string, map: (s: string) => string): string[]
export function lines(path: string, map: (s: string) => Promise<string>): Promise<string[]>
export function lines(_p: string, _m: any): any {}
lines('x', async (s) => s).then((l) => l.length)

export function bytes(path: string, encoding?: 'utf8'): string
export function bytes(path: string, encoding: null): { size: number }
export function bytes(_p: string, _e?: any): any {}
bytes('x', null).size

interface Later { then(done: (text: { html: string }) => void): void; cancel(): void }
export const render = async (l: Later) => (await l).html

class Base { base = 1; test() { return this instanceof More && this.more } }
class More extends Base { more = 2 }

class Event<T extends { id: string } = { id: string }> { constructor(public type: string, public data: T) {} }
export const e = new Event('a', { id: 'x', extra: true })

declare function assert(x: unknown): asserts x
const isMore = (x: Base): x is More => x instanceof More
export const m = (b: Base) => { assert(isMore(b)); return b.more }

interface Box<T> { kind: 'box'; inner: T }
declare function use<T>(x: Promise<T> | Box<T>): T
declare const boxed: Box<{ label: string }>
use(boxed).label

const own = { then(done: (n: number) => void) { done(1) } }
declare const either: typeof own | Promise<number>
either.then((n) => n, () => 0)

type Row = { id: number }
declare const answer: () => Row[]
declare function derived<T extends object = {}>(
  fn: (draft: T) => void | T | Promise<void | T> | AsyncIterable<void | T>,
  seed: T,
): T
export const ids = derived(() => answer(), []).map((r) => r.id)
export const more = derived(() => answer().map((r) => ({ id: r.id })), [] as Row[]).some((r) => r.id === 1)

type Held<D> = { data?: D; error?: string }
const helper = <D, T = Held<D>>(all: Map<string, any>, key: string) => {
  const put = (v: T) => void all.set(key, v)
  return [() => (all.get(key) || {}) as T, put] as const
}
export function held<Data>(all: Map<string, any>) {
  const [get, set] = helper<Data, Held<Data> & { _c?: Data }>(all, 'a')
  const [plain] = helper<Data>(all, 'a')
  set({ data: get().data, _c: get()._c, error: plain().error })
  return get().error?.length
}

interface Client { a: number }
interface Srv<C extends Client = Client> { clients: ReadonlySet<C> }
type Of<S extends Srv<Client>> = S['clients'] extends ReadonlySet<infer C extends Client> ? C : never
declare function serve<S extends Srv<Client>>(o: { on: S; cb: (c: Of<S>) => void }): void
declare const listening: Srv<Client & { b: string }>
serve({ on: listening, cb: (c) => [c.a, c.b] })
