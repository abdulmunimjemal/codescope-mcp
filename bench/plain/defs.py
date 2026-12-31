#!/usr/bin/env python3
"""Does the reader for languages without types find what a full grammar finds?

    PYTHONPATH=DIR defs.py CODESCOPE LANGUAGE=PROJECT...   (DIR has tree-sitter-language-pack, `pip install --target`)

Functions, methods and types: how many of the grammar's are found on the same line, how many of ours the grammar has,
and how many end on the same line. Files with a syntax error for the grammar are left out."""
import collections, json, os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from tree_sitter_language_pack import get_parser

F, T = "f", "t"
def field(*names):
    def go(n):
        for x in names:
            c = n.child_by_field_name(x)
            if c: return c
    return go
def first(*kinds):
    def go(n):
        for c in n.named_children:
            if c.type in kinds: return c
            if c.type in ("signature", "type_head", "call_expression", "where_expression", "typed_expression", "binary_expression", "class_signature", "let_binding", "module_binding", "type_binding", "definition", "type_system_definition", "macro_lhs", "parametrized_type_expression", "function_declarator", "pointer_declarator", "function_signature"):
                r = go(c)
                if r: return r
    return go
name = field("name")
idents = first("identifier", "simple_identifier", "type_identifier", "name")
def elixir(n):
    t = n.child_by_field_name("target")
    if not t or t.text not in (b"def", b"defp", b"defmacro", b"defmacrop", b"defmodule", b"defguard", b"defprotocol", b"defdelegate"): return
    a = next((c for c in n.children if c.type == "arguments"), None)
    c = a and a.named_children and a.named_children[0]
    while c and c.type in ("binary_operator", "call"):
        if c.type == "binary_operator" and c.child_by_field_name("operator") and c.child_by_field_name("operator").text not in (b"when", b"\\\\"): return
        c = c.child_by_field_name("target") or c.child_by_field_name("left")
    return c if c and c.type in ("identifier", "alias") else None
def lua(n):
    c = n.child_by_field_name("name")
    while c and c.type in ("dot_index_expression", "method_index_expression"):
        c = c.child_by_field_name("field") or c.child_by_field_name("method")
    return c
def ruby(n):
    c = n.child_by_field_name("name")
    return c.child_by_field_name("name") if c and c.type == "scope_resolution" else c
def given(n):  # r: `name <- function`
    p = n.parent
    if p and p.type == "binary_operator" and p.child_by_field_name("rhs") == n and p.child_by_field_name("lhs").type == "identifier": return p.child_by_field_name("lhs")
def once(n):  # the first clause of several
    c = n.child_by_field_name("name")
    q = n.prev_named_sibling
    while q and q.type in ("comment", "haddock"): q = q.prev_named_sibling
    if q and q.type == n.type and q.child_by_field_name("name") and c and q.child_by_field_name("name").text == c.text: return
    return c
def hcl(n):
    ls = [c for c in n.children if c.type == "string_lit"]
    k = n.children[0].text
    if ls and k in (b"resource", b"data", b"module"): return next(c for c in ls[-1].children if c.type == "template_literal")
def erl(n):
    c = n.named_children[0]
    return c.child_by_field_name("name") if c.type == "function_clause" and not (n.prev_named_sibling and n.prev_named_sibling.type == "fun_decl" and n.prev_named_sibling.named_children[0].child_by_field_name("name").text == c.child_by_field_name("name").text) else None
def ocaml(n):
    if n.parent.type == "let_expression" or n.parent.parent and n.parent.parent.type == "let_expression": return
    c = n.named_children[0]
    fun = any(x.type == "parameter" for x in n.named_children) or n.named_children[-1].type in ("function_expression", "fun_expression")
    return c if c.type == "value_name" and fun else None
def last(n):
    ids = []
    for c in n.children:
        if c.type == "formal_parameter_list": break
        if c.type == "identifier": ids.append(c)
    return ids[-1] if ids else None
def said(n):  # elixir: one of several clauses
    c, q = elixir(n), n.prev_named_sibling
    while q and q.type in ("comment", "unary_operator"): q = q.prev_named_sibling
    if c and q and q.type == "call" and (d := elixir(q)) and d.text == c.text and q.child_by_field_name("target").text == n.child_by_field_name("target").text: return
    return c
OF = {
    "ruby": ("Ruby", {"method": (F, name), "singleton_method": (F, name), "class": (T, ruby), "module": (T, ruby)}),
    "kotlin": ("Kotlin", {"function_declaration": (F, first("simple_identifier")), "class_declaration": (T, first("type_identifier")), "object_declaration": (T, first("type_identifier"))}),
    "scala": ("Scala", {"function_definition": (F, name), "function_declaration": (F, name), "class_definition": (T, name), "object_definition": (T, name), "trait_definition": (T, name), "enum_definition": (T, name)}),
    "swift": ("Swift", {"function_declaration": (F, name), "protocol_function_declaration": (F, name), "init_declaration": (F, name), "class_declaration": (T, name), "protocol_declaration": (T, name)}),
    "objc": ("Objective-C", {"method_definition": (F, first("identifier")), "method_declaration": (F, first("identifier")), "class_implementation": (T, first("identifier")), "class_interface": (T, first("identifier")), "protocol_declaration": (T, first("identifier"))}),
    "dart": ("Dart", {"function_signature": (F, name), "constructor_signature": (F, last), "constant_constructor_signature": (F, last), "factory_constructor_signature": (F, last), "extension_type_declaration": (T, name), "class_definition": (T, name), "enum_declaration": (T, name), "extension_declaration": (T, name), "mixin_declaration": (T, first("identifier"))}),
    "lua": ("Lua", {"function_declaration": (F, lua)}),
    "elixir": ("Elixir", {"call": (F, said)}),
    "erlang": ("Erlang", {"fun_decl": (F, erl), "record_decl": (T, name)}),
    "bash": ("Shell", {"function_definition": (F, name)}),
    "r": ("R", {"function_definition": (F, given)}),
    "julia": ("Julia", {"function_definition": (F, idents), "macro_definition": (F, idents), "struct_definition": (T, idents), "abstract_definition": (T, idents), "module_definition": (T, idents)}),
    "haskell": ("Haskell", {"signature": (F, lambda n: name(n) if n.parent.type == "declarations" else None), "data_type": (T, name), "newtype": (T, name), "type_synomym": (T, name), "class": (T, name)}),
    "ocaml": ("OCaml", {"let_binding": (F, ocaml), "module_binding": (T, first("module_name")), "type_binding": (T, name)}),
    "perl": ("Perl", {"subroutine_declaration_statement": (F, name)}),
    "solidity": ("Solidity", {"function_definition": (F, name), "modifier_definition": (F, name), "contract_declaration": (T, name), "library_declaration": (T, name), "interface_declaration": (T, name), "struct_declaration": (T, name), "event_definition": (T, name), "error_declaration": (T, name), "enum_declaration": (T, name)}),
    "hcl": ("Terraform", {"block": (T, hcl)}),
    "proto": ("Protobuf", {"message_name": (T, idents), "service_name": (T, idents), "rpc_name": (F, idents), "enum_name": (T, idents)}),
    "graphql": ("GraphQL", {k: (T, first("name")) for k in ("object_type_definition", "interface_type_definition", "enum_type_definition", "input_object_type_definition", "union_type_definition", "scalar_type_definition")}),
}
KIND = {"function": F, "method": F, "macro": F, "class": T, "interface": T, "enum": T, "type": T, "namespace": T, "struct": T}

def one(tool, lang, dir_, show):
    says, nodes = OF[lang]
    dump = tempfile.mktemp()
    subprocess.run([tool, "debug", dir_, "--dump", dump], check=True, capture_output=True)
    got = collections.defaultdict(dict)
    more = set()
    for path, line, end, nm, kind, l, also in json.load(open(dump))["named"]:
        if l == says and kind in KIND: got[path][(line, nm, KIND[kind])] = end
        if l == says: got[path]
        more |= {(path, x, nm) for x in also}
    os.remove(dump)
    parser, want, n = get_parser(lang), collections.defaultdict(dict), 0
    for path in sorted(got)[:400]:
        tree = parser.parse(open(os.path.join(dir_, path), "rb").read())
        if tree.root_node.has_error:
            del got[path]
            continue
        n += 1
        stack = [tree.root_node]
        while stack:
            x = stack.pop()
            stack += x.children
            k, find = nodes.get(x.type, (None, None))
            c = k and find(x)
            if c:
                nm = c.text.decode().strip("`()") if lang in ("r", "haskell") else c.text.decode().strip("`").split(".")[-1]
                if lang == "elixir": k = T if x.child_by_field_name("target").text in (b"defmodule", b"defprotocol") else F
                body = x
                if x.type.endswith("_signature") and x.parent and x.parent.type == "method_signature": body = x.parent
                if body.next_named_sibling and body.next_named_sibling.type == "function_body": body = body.next_named_sibling
                if x.type.endswith("_name"): body = x.parent
                end = body.end_point[0] + (body.end_point[1] > 0)
                want[path][(c.start_point[0] + 1, nm, k)] = end
    a = {(p, *k): e for p in want for k, e in want[p].items()}
    a = {k: e for k, e in a.items() if k[:3] not in more}  # one of several clauses of the same function
    b = {(p, *k): e for p in got if p in want or True for k, e in got[p].items()}
    paths = set(sorted(p for p in got))
    b = {k: e for k, e in b.items() if k[0] in paths}
    if len(got) > 400: b = {k: e for k, e in b.items() if k[0] in set(sorted(got)[:400])}
    hit = [k for k in a if k in b]
    ends = sum(a[k] == b[k] for k in hit)
    out = f"{says:12} {n:4} files  {len(a):5} declared  found {100*len(hit)/max(1,len(a)):5.1f}%  right {100*len(hit)/max(1,len(b)):5.1f}%  same end {100*ends/max(1,len(hit)):5.1f}%"
    if show:
        out += "".join(f"\n   - {k[0]}:{k[1]} {k[2]}" for k in [k for k in a if k not in b][:show])
        out += "".join(f"\n   + {k[0]}:{k[1]} {k[2]}" for k in [k for k in b if k not in a][:show])
        out += "".join(f"\n   ~ {k[0]}:{k[1]} {k[2]} {a[k]} not {b[k]}" for k in [k for k in hit if a[k] != b[k]][:show // 2])
    return out

show = int(os.environ.get("SHOW", 0))
with ThreadPoolExecutor(3) as pool:
    for r in pool.map(lambda a: one(sys.argv[1], *a.split("=", 1), show), sys.argv[2:]):
        print(r, flush=True)
