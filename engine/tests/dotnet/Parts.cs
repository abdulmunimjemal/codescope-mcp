// A package with one of everything that `src/nom/clr.rs` reads.
using System;
using System.Collections.Generic;

namespace Parts
{
    /// <summary>What it is based on, and something to override.</summary>
    public abstract class Machine : IDisposable
    {
        public const int Most = 9;
        public static Machine Shared => null;
        public string Name { get; set; }
        public int Speed;
        public event Action<string> Stopped { add { } remove { } }
        public Machine this[int at] => null;
        protected abstract void OnTurn(int by);
        protected virtual string Say() => null;
        public void Turn(int by, bool fast = false) { }
        public void Load(string from, params int[] sizes) { }
        public bool TryFind(string name, out Gear found) { found = null; return false; }
        public T Get<T>() where T : Machine => null;
        public (int Teeth, string Label) Size() => default;
        public void Dispose() { }
        internal void Hidden() { }
        private void Secret() { }

        public sealed class Options { public int Limit { get; set; } }
    }

    public class Gear : Machine
    {
        public Gear(int teeth) { }
        public int Teeth => 0;
        protected override void OnTurn(int by) { }
        public static implicit operator int(Gear g) => 0;
    }

    public interface IShelf<T>
    {
        T Take(string name);
        void Put(string name, T it);
    }

    public class Box<T> : IShelf<T>
    {
        public T Take(string name) => default;
        public void Put(string name, T it) { }
        public List<T> All => null;
    }

    public enum Kind { Small, Large }

    public delegate int Rate(Gear g);

    public static class Tools
    {
        public static int Rank(Rate by) => 0;
    }
}

namespace Parts.More
{
    public static class GearExtensions
    {
        public static Gear Oiled(this Gear g, int times = 1) => g;
        public static IEnumerable<T> Sorted<T>(this IEnumerable<T> all, Func<T, int> by) => all;
    }
}
