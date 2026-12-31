class Base { constructor(protected a: number) {} base() {} }
class Sync extends Base { setAcks() {} }
type Ctor<T, A extends any[]> = { new (...a: A): T };
declare function m1<T extends Base>(S: Ctor<T, [number]>): T;
m1(Sync).setAcks();
const m2 = <T extends Base>(S: Ctor<T, [number]>) => new S(1);
m2(Sync).setAcks();
const m3 = <T extends Base>(S: Ctor<T, [number]>) => { const sut = new S(1); return { sut }; };
m3(Sync).sut.setAcks();
function m4<T extends Base>(S: Ctor<T, [number]>, o: { a?: 1 } = {}) { const sut = new S(1); return { sut, o }; }
const { sut } = m4(Sync); sut.setAcks();
export {};
