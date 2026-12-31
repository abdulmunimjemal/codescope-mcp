// A .NET small enough to read: what `Parts.cs` and the test beside it need, and no more.
using System.Collections.Generic;

namespace System
{
    public class Object { public virtual string ToString() => null; public virtual bool Equals(object o) => false; public virtual int GetHashCode() => 0; public Type GetType() => null; }
    public abstract class ValueType { }
    public abstract class Enum : ValueType { }
    public class Attribute { }
    public class Exception { public Exception() { } public Exception(string message) { } public string Message => null; }
    public class Type { public string Name => null; }
    public abstract class Array : Collections.IEnumerable { public int Length => 0; public Collections.IEnumerator GetEnumerator() => null; }
    public abstract class Delegate { }
    public abstract class MulticastDelegate : Delegate { }
    public struct Void { }
    public struct Boolean { }
    public struct Char { }
    public struct Byte { }
    public struct Int32 { public static int Parse(string s) => 0; public string ToString(string format) => null; }
    public struct Int64 { }
    public struct IntPtr { }
    public struct UIntPtr { }
    public struct Nullable<T> where T : struct { public bool HasValue => false; public T Value => default; public T GetValueOrDefault() => default; }
    public sealed class String : IEnumerable<char>
    {
        public int Length => 0;
        public string Trim() => null;
        public string ToUpper() => null;
        IEnumerator<char> IEnumerable<char>.GetEnumerator() => null;
        Collections.IEnumerator Collections.IEnumerable.GetEnumerator() => null;
    }
    public interface IDisposable { void Dispose(); }
    public delegate void Action();
    public delegate void Action<in T>(T it);
    public delegate R Func<out R>();
    public delegate R Func<in T, out R>(T it);
    public sealed class ParamArrayAttribute : Attribute { }
    public sealed class ObsoleteAttribute : Attribute { }
    public enum AttributeTargets { All }
    public sealed class AttributeUsageAttribute : Attribute { public AttributeUsageAttribute(AttributeTargets on) { } public bool AllowMultiple { get; set; } public bool Inherited { get; set; } }
    public static class Console { public static void WriteLine(string s) { } public static void WriteLine(object o) { } }
    public struct ValueTuple<A, B> { public A Item1; public B Item2; public ValueTuple(A a, B b) { Item1 = a; Item2 = b; } }
}

namespace System.Collections
{
    public interface IEnumerator { object Current { get; } bool MoveNext(); }
    public interface IEnumerable { IEnumerator GetEnumerator(); }
}

namespace System.Collections.Generic
{
    public interface IEnumerator<out T> : IEnumerator, IDisposable { new T Current { get; } }
    public interface IEnumerable<out T> : IEnumerable { new IEnumerator<T> GetEnumerator(); }
    public interface IReadOnlyList<out T> : IEnumerable<T> { int Count { get; } T this[int at] { get; } }
    public abstract class List<T> : IReadOnlyList<T>
    {
        public int Count => 0;
        public T this[int at] => default;
        public void Add(T it) { }
        public IEnumerator<T> GetEnumerator() => null;
        IEnumerator IEnumerable.GetEnumerator() => null;
    }
}

namespace System.Linq
{
    public static class Enumerable
    {
        public static IEnumerable<R> Select<T, R>(this IEnumerable<T> all, Func<T, R> f) => null;
        public static T First<T>(this IEnumerable<T> all) => default;
    }
}

namespace System.Threading.Tasks
{
    public class Task { }
    public class Task<T> : Task { public T Result => default; }
}

namespace System.Reflection
{
    public sealed class DefaultMemberAttribute : Attribute { public DefaultMemberAttribute(string name) { } }
}

namespace System.Runtime.CompilerServices
{
    public sealed class ExtensionAttribute : Attribute { }
    public sealed class RuntimeCompatibilityAttribute : Attribute { public bool WrapNonExceptionThrows { get; set; } }
    public sealed class CompilationRelaxationsAttribute : Attribute { public CompilationRelaxationsAttribute(int to) { } }
    public sealed class TupleElementNamesAttribute : Attribute { public TupleElementNamesAttribute(string[] names) { } }
    public static class RuntimeFeature { public const string DefaultImplementationsOfInterfaces = "", CovariantReturnsOfClasses = ""; }
}

namespace System.Diagnostics
{
    public sealed class DebuggableAttribute : Attribute { public DebuggableAttribute(DebuggingModes how) { } public enum DebuggingModes { None } }
}
