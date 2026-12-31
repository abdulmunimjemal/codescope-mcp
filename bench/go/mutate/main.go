// How good is `codescope check` at finding what an edit breaks in Go?
//
//	mutate ROOT CODESCOPE COUNT SEED
//
// Makes one deliberate breaking edit at a time in a scratch copy of a project and
// compares the reported lines with the new errors of the Go type checker. The
// packages an edit can reach are checked again in memory.
package main

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"go/types"
	"math/rand"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"

	"golang.org/x/tools/go/packages"
)

type edit struct {
	kind, file, name string
	a, b             int
	by               string
}
type at struct {
	file string
	line int
}
type imp func(string) (*types.Package, error)

func (f imp) Import(p string) (*types.Package, error) { return f(p) }

var fset = token.NewFileSet()
var root string
var relevant = regexp.MustCompile(`undefined:|undefined \(|not enough arguments|too many arguments|unknown field|could not import|is not a type|does not implement`)

func rel(p string) string { r, _ := filepath.Rel(root, p); return r }

// Type errors of every package that can see `file`, with `tree` in its place.
func check(all []*packages.Package, file string, tree *ast.File) map[at]string {
	out := map[at]string{}
	done := map[*packages.Package]*types.Package{}
	in := map[*packages.Package]bool{}
	packages.Visit(all, func(p *packages.Package) bool {
		for _, f := range p.CompiledGoFiles {
			if !strings.HasPrefix(rel(f), "..") {
				in[p] = true
			}
		}
		return true
	}, nil)
	var touched func(p *packages.Package) bool
	memo := map[*packages.Package]bool{}
	touched = func(p *packages.Package) bool {
		if v, ok := memo[p]; ok || !in[p] {
			return v
		}
		memo[p] = false
		for _, f := range p.CompiledGoFiles {
			if f == file {
				memo[p] = true
			}
		}
		for _, d := range p.Imports {
			if touched(d) {
				memo[p] = true
			}
		}
		return memo[p]
	}
	var one func(p *packages.Package) *types.Package
	one = func(p *packages.Package) *types.Package {
		if t, ok := done[p]; ok {
			return t
		}
		if !touched(p) {
			return p.Types
		}
		files := make([]*ast.File, len(p.Syntax))
		for i, f := range p.Syntax {
			files[i] = f
			if fset.Position(f.Package).Filename == file {
				files[i] = tree
			}
		}
		conf := types.Config{Sizes: p.TypesSizes, Importer: imp(func(path string) (*types.Package, error) {
			if path == "unsafe" {
				return types.Unsafe, nil
			}
			if d := p.Imports[path]; d != nil {
				return one(d), nil
			}
			return nil, fmt.Errorf("no package %s", path)
		}), Error: func(err error) {
			e := err.(types.Error)
			q := fset.PositionFor(e.Pos, false)
			// The compiler points at the closing bracket; a reader looks for the name.
			if strings.Contains(e.Msg, "arguments in call to") {
				if p := calledAt(files, e.Pos); p.IsValid() {
					q = fset.PositionFor(p, false)
				}
			}
			if !strings.HasPrefix(e.Msg, "\t") {
				k := at{rel(q.Filename), q.Line}
				if _, ok := out[k]; !ok {
					out[k] = e.Msg
				}
			}
		}}
		if p.Module != nil && p.Module.GoVersion != "" {
			conf.GoVersion = "go" + p.Module.GoVersion
		}
		t, _ := conf.Check(p.PkgPath, fset, files, nil)
		done[p] = t
		return t
	}
	for _, p := range all {
		one(p)
	}
	return out
}

// The name of the innermost call around `pos`.
func calledAt(files []*ast.File, pos token.Pos) token.Pos {
	found := token.NoPos
	for _, f := range files {
		if pos < f.FileStart || pos > f.FileEnd {
			continue
		}
		ast.Inspect(f, func(n ast.Node) bool {
			if n == nil || pos < n.Pos() || pos > n.End() {
				return false
			}
			if c, ok := n.(*ast.CallExpr); ok && pos >= c.Lparen && pos <= c.Rparen {
				switch x := ast.Unparen(c.Fun).(type) {
				case *ast.SelectorExpr:
					found = x.Sel.Pos()
				case *ast.Ident:
					found = x.Pos()
				}
			}
			return true
		})
	}
	return found
}

func main() {
	root, _ = filepath.Abs(os.Args[1])
	root, _ = filepath.EvalSymlinks(root)
	tool := os.Args[2]
	count, _ := strconv.Atoi(os.Args[3])
	seed, _ := strconv.Atoi(os.Args[4])
	rnd := rand.New(rand.NewSource(int64(seed)))
	all, err := packages.Load(&packages.Config{Mode: packages.LoadAllSyntax | packages.NeedModule, Dir: root, Fset: fset, Tests: true}, "./...")
	if err != nil {
		panic(err)
	}
	texts := map[string][]byte{}
	kinds := map[string][]edit{}
	put := func(e edit) { kinds[e.kind] = append(kinds[e.kind], e) }
	for _, p := range all {
		for _, f := range p.Syntax {
			name := fset.Position(f.Package).Filename
			if texts[name] != nil || strings.HasPrefix(rel(name), "..") {
				continue
			}
			texts[name], _ = os.ReadFile(name)
			if strings.HasSuffix(name, "_test.go") {
				continue
			}
			collect(f, name, p.TypesInfo, put, rnd)
		}
	}
	var names []string
	for k := range kinds {
		names = append(names, k)
	}
	sort.Strings(names)
	seen, unseen := map[string]bool{}, 0
	for n := range texts {
		seen[rel(n)] = true
	}
	base := check(all, "", nil)
	score := map[string]map[string]int{}
	var detail []string
	var spent time.Duration
	for i := 0; i < count; i++ {
		pool := kinds[names[i%len(names)]]
		e := pool[rnd.Intn(len(pool))]
		old := texts[e.file]
		now := append(append(append([]byte{}, old[:e.a]...), e.by...), old[e.b:]...)
		tree, err := parser.ParseFile(fset, e.file, now, parser.SkipObjectResolution)
		if err != nil {
			continue
		}
		errs := check(all, e.file, tree)
		line := strings.Count(string(old[:e.a]), "\n") + 1
		added := strings.Count(e.by, "\n") - strings.Count(string(old[e.a:e.b]), "\n")
		want, new := map[at]bool{}, map[at]bool{}
		for k, m := range errs {
			back := k
			if k.file == rel(e.file) && k.line > line {
				back.line -= added
			}
			if _, had := base[back]; had {
				continue
			}
			new[k] = true
			if relevant.MatchString(m) {
				want[k] = true
			}
		}
		os.WriteFile(e.file, now, 0o644)
		t := time.Now()
		raw, _ := exec.Command(tool, "check", "--json", "--root", root).Output()
		spent += time.Since(t)
		os.WriteFile(e.file, old, 0o644)
		var r struct {
			Problems []struct {
				File, Problem string
				Line          int
			}
			Unsure []struct {
				File string
				Line int
			}
		}
		if err := json.Unmarshal(raw, &r); err != nil {
			fmt.Println("no answer for", e.kind, e.file, string(raw))
			continue
		}
		got, soft := map[at]string{}, map[at]bool{}
		for _, p := range r.Problems {
			soft[at{p.File, p.Line}] = true
			// Files of other systems and modules are not in this build: nobody to ask.
			if !seen[p.File] {
				unseen++
				continue
			}
			if p.Problem != "follows" {
				got[at{p.File, p.Line}] = p.Problem
			}
		}
		for _, p := range r.Unsure {
			soft[at{p.File, p.Line}] = true
		}
		s := score[e.kind]
		if s == nil {
			s = map[string]int{}
			score[e.kind] = s
		}
		s["edits"]++
		s["want"] += len(want)
		s["said"] += len(got)
		hit := 0
		for k := range want {
			if _, ok := got[k]; ok {
				hit++
			} else if !soft[k] {
				detail = append(detail, fmt.Sprintf("MISS  %s %s %s: %s:%d %.110s", e.kind, rel(e.file), e.name, k.file, k.line, errs[k]))
			}
			if soft[k] {
				s["told"]++
			}
		}
		s["hit"] += hit
		for k, p := range got {
			if new[k] {
				s["right"]++
			} else {
				detail = append(detail, fmt.Sprintf("ALONE %s %s %s: %s:%d %s", e.kind, rel(e.file), e.name, k.file, k.line, p))
			}
		}
		if len(want) > 0 {
			s["broke"]++
			if hit > 0 {
				s["noticed"]++
			}
		} else if len(new) == 0 { // no error of any kind
			s["quiet"]++
			if len(got) > 0 {
				s["cried"]++
			}
		}
	}
	pc := func(a, b int) string {
		if b == 0 {
			return "    -"
		}
		return fmt.Sprintf("%5.1f", 100*float64(a)/float64(b))
	}
	total := map[string]int{}
	show := func(k string, v map[string]int) {
		fmt.Printf("%-20s edits %4d  noticed %s  lines %5d found %s (+unsure %s)  reported %5d agreed %s  no compiler error %d, reported anyway %d\n",
			k, v["edits"], pc(v["noticed"], v["broke"]), v["want"], pc(v["hit"], v["want"]), pc(v["told"], v["want"]), v["said"], pc(v["right"], v["said"]), v["quiet"], v["cried"])
	}
	fmt.Printf("%s  %d edits, %d ms per check\n", filepath.Base(root), count, spent.Milliseconds()/int64(count))
	for _, k := range names {
		if score[k] != nil {
			show(k, score[k])
			for x, n := range score[k] {
				total[x] += n
			}
		}
	}
	show("ALL", total)
	b, _ := json.Marshal(total)
	fmt.Println("JSON", string(b))
	fmt.Println("reported in files outside this build:", unseen)
	sort.Strings(detail)
	fmt.Println(strings.Join(detail, "\n"))
}

func collect(f *ast.File, file string, info *types.Info, put func(edit), rnd *rand.Rand) {
	off := func(p token.Pos) int { return fset.PositionFor(p, false).Offset }
	rename := func(kind string, id *ast.Ident) {
		put(edit{kind, file, id.Name, off(id.Pos()), off(id.End()), id.Name + "Renamed"})
	}
	for _, d := range f.Decls {
		switch d := d.(type) {
		case *ast.FuncDecl:
			if d.Name.Name == "init" || d.Name.Name == "main" || d.Name.Name == "_" {
				continue
			}
			if d.Recv == nil {
				rename("rename function", d.Name)
			} else {
				rename("rename method", d.Name)
				put(edit{"delete method", file, d.Name.Name, off(d.Pos()), off(d.End()), ""})
			}
			ps := d.Type.Params
			variadic := false
			for _, p := range ps.List {
				if _, ok := p.Type.(*ast.Ellipsis); ok {
					variadic = true
				}
			}
			named := len(ps.List) == 0 || len(ps.List[0].Names) > 0
			if !variadic && named {
				by := "added int"
				if len(ps.List) > 0 {
					by = ", added int"
				}
				at := off(ps.Closing)
				if len(ps.List) > 0 {
					at = off(ps.List[len(ps.List)-1].End())
				}
				put(edit{"new parameter", file, d.Name.Name, at, at, by})
			}
		case *ast.GenDecl:
			for _, s := range d.Specs {
				switch s := s.(type) {
				case *ast.TypeSpec:
					rename("rename type", s.Name)
					if it, ok := s.Type.(*ast.InterfaceType); ok && s.TypeParams == nil && len(it.Methods.List) > 0 && len(it.Methods.List[0].Names) > 0 {
						at := off(it.Methods.Closing)
						put(edit{"new interface method", file, s.Name.Name, at, at, "\nAddedMethod()\n"})
					}
					if st, ok := s.Type.(*ast.StructType); ok {
						for _, x := range st.Fields.List {
							for _, n := range x.Names {
								rename("rename field", n)
							}
						}
					}
				case *ast.ValueSpec:
					for _, n := range s.Names {
						if n.Name != "_" {
							rename("rename variable", n)
						}
					}
				}
			}
		}
	}
	ast.Inspect(f, func(n ast.Node) bool {
		if x, ok := n.(*ast.SelectorExpr); ok {
			put(edit{"invented member", file, x.Sel.Name, off(x.Sel.End()), off(x.Sel.End()), "Invented"})
		}
		if x, ok := n.(*ast.CallExpr); ok && len(x.Args) > 1 && !x.Ellipsis.IsValid() {
			put(edit{"dropped argument", file, "", off(x.Args[len(x.Args)-2].End()), off(x.Args[len(x.Args)-1].End()), ""})
		}
		return true
	})
}
