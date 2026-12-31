type Mw = (c: { req: string }, next: () => Promise<void>) => Promise<void>;
type Res = Response & { _format?: 'x' };
type H<V> = ((c: { req: string }) => Promise<Response>) & { respondWith(f: (c: number, v: V) => Res): Response };
declare function def<Q>(o: { query: { parse(): Q } }): {
  <V>(h: (c: { req: string }, i: { query: Q }) => V): H<V>;
  <A extends Mw, V>(a: A, h: (c: { req: string }, i: { query: Q }) => V): H<V>;
};
const after: Mw = async (c, next) => { await next(); };
const loader = def({ query: { parse: () => ({ n: 1 }) } })(after, (c, { query }) => { return { n: query.n }; });
loader.respondWith((c, v) => new Response(String(v.n)));
declare function drop<T>(d: readonly T[], n: number, r: (x: T) => number): T[];
drop([{ a: 5, b: 'x' }], 1, ({ a }: { readonly a: number }) => a);
export {};
