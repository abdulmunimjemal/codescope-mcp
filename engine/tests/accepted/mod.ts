export * as inner from './deep';
const d = { inner: { deep() {} } };
export default d;
