// Ground truth for Go: which declaration every identifier means, by the Go type checker.
//
//	oracle ROOT OUT.json
//
// Only declarations of the project that other code can name count: package level,
// fields and methods. Needs golang.org/x/tools/go/packages.
package main

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/token"
	"go/types"
	"os"
	"path/filepath"
	"strings"

	"golang.org/x/tools/go/packages"
)

type Site struct {
	File string   `json:"file"`
	Pos  int      `json:"pos"`
	Line int      `json:"line"`
	Col  int      `json:"col"`
	Name string   `json:"name"`
	Kind string   `json:"kind"`
	To   []string `json:"to"`
}

func main() {
	root, _ := filepath.EvalSymlinks(os.Args[1])
	root, _ = filepath.Abs(root)
	out := map[string][]Site{"sites": {}, "keys": {}, "untyped": {}, "local": {}}
	seen := map[string]bool{}
	errs := 0
	var mods []string
	filepath.Walk(root, func(p string, i os.FileInfo, err error) error {
		if err == nil && i.IsDir() && (i.Name() == "vendor" || i.Name() == "testdata" || strings.HasPrefix(i.Name(), ".")) && p != root {
			return filepath.SkipDir
		}
		if err == nil && i.Name() == "go.mod" {
			mods = append(mods, filepath.Dir(p))
		}
		return nil
	})
	for _, mod := range mods {
		fset := token.NewFileSet()
		pkgs, err := packages.Load(&packages.Config{Mode: packages.NeedName | packages.NeedSyntax | packages.NeedTypes | packages.NeedTypesInfo | packages.NeedFiles | packages.NeedCompiledGoFiles | packages.NeedImports | packages.NeedDeps, Dir: mod, Fset: fset, Tests: true}, "./...")
		if err != nil {
			fmt.Fprintln(os.Stderr, mod, err)
			continue
		}
		for _, p := range pkgs {
			errs += len(p.Errors)
			for i, e := range p.Errors {
				if i < 2 {
					fmt.Fprintln(os.Stderr, e)
				}
			}
			for _, f := range p.Syntax {
				one(fset, root, p, f, out, seen)
			}
		}
	}
	b, _ := json.Marshal(out)
	os.WriteFile(os.Args[2], b, 0o644)
	fmt.Println(root, "modules", len(mods), "sites", len(out["sites"]), "keys", len(out["keys"]), "untyped", len(out["untyped"]), "errors", errs)
}

func one(fset *token.FileSet, root string, p *packages.Package, f *ast.File, out map[string][]Site, seen map[string]bool) {
	rel := func(at token.Pos) (string, token.Position) {
		q := fset.PositionFor(at, false)
		r, err := filepath.Rel(root, q.Filename)
		if err != nil || strings.HasPrefix(r, "..") {
			return "", q
		}
		return r, q
	}
	calls, keys := map[*ast.Ident]bool{}, map[*ast.Ident]bool{}
	ast.Inspect(f, func(n ast.Node) bool {
		switch n := n.(type) {
		case *ast.CallExpr:
			e := n.Fun
			for {
				switch x := e.(type) {
				case *ast.ParenExpr:
					e = x.X
					continue
				case *ast.IndexExpr:
					e = x.X
					continue
				case *ast.IndexListExpr:
					e = x.X
					continue
				case *ast.SelectorExpr:
					calls[x.Sel] = true
				case *ast.Ident:
					calls[x] = true
				}
				break
			}
		case *ast.KeyValueExpr:
			if id, ok := n.Key.(*ast.Ident); ok {
				if v, ok := p.TypesInfo.Uses[id].(*types.Var); ok && v.IsField() {
					keys[id] = true
				}
			}
		}
		return true
	})
	ast.Inspect(f, func(n ast.Node) bool {
		id, ok := n.(*ast.Ident)
		if !ok {
			return true
		}
		file, q := rel(id.Pos())
		k := fmt.Sprint(file, ":", q.Offset)
		if file == "" || seen[k] {
			return true
		}
		obj := p.TypesInfo.Uses[id]
		if obj == nil {
			if p.TypesInfo.Defs[id] == nil && id.Name != "_" && f.Name != id {
				if _, ok := p.TypesInfo.Defs[id]; !ok {
					out["untyped"] = append(out["untyped"], Site{File: file, Pos: q.Offset, Line: q.Line, Col: q.Column, Name: id.Name, Kind: "use"})
				}
			}
			return true
		}
		field := false
		switch o := obj.(type) {
		case *types.Func:
			obj = o.Origin()
			field = o.Type().(*types.Signature).Recv() != nil
		case *types.Var:
			obj = o.Origin()
			field = o.IsField()
		case *types.PkgName, *types.Label, *types.Nil, *types.Builtin:
			return true
		}
		if !field && (obj.Pkg() == nil || obj.Parent() != obj.Pkg().Scope()) {
			// Something of one function: no claim about this line can be judged.
			if obj.Pkg() != nil {
				out["local"] = append(out["local"], Site{File: file, Pos: q.Offset, Line: q.Line, Col: q.Column, Name: id.Name, Kind: "use"})
			}
			return true
		}
		to, tq := rel(obj.Pos())
		if to == "" || !obj.Pos().IsValid() {
			return true
		}
		seen[k] = true
		kind := "use"
		if _, ok := obj.(*types.TypeName); ok {
			kind = "type"
		} else if calls[id] {
			kind = "call"
		}
		s := Site{File: file, Pos: q.Offset, Line: q.Line, Col: q.Column, Name: id.Name, Kind: kind, To: []string{fmt.Sprint(to, ":", tq.Line)}}
		if keys[id] {
			s.Kind = "key"
			out["keys"] = append(out["keys"], s)
		} else {
			out["sites"] = append(out["sites"], s)
		}
		return true
	})
}
