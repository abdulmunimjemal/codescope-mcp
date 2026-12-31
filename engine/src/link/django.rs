//! Django: which class a manager gives objects of, which one a text names, and the names
//! that a reference gives the class it points to. What a query itself offers is in
//! `django.txt`.

use super::*;

pub struct Django {
    model: Gid,
    /// `QuerySet` and `BaseManager`.
    queries: [Gid; 2],
    manager: Gid,
    /// `settings.AUTH_USER_MODEL`
    user: Option<Gid>,
    /// Classes in the files for models, by name.
    named: FxHashMap<Name, Vec<Gid>>,
    /// (class pointed to, name of the way back) -> class that points, and is it a single one.
    back: FxHashMap<(Gid, Name), (Gid, bool)>,
    /// Class of a manager -> the only model that has one.
    manages: FxHashMap<Gid, Gid>,
    /// What Django writes for some field: `get_status_display`, `owner_id`.
    made: FxHashSet<Name>,
}

const OBJECTS: Name = nm("objects");
const AUTH_USER_MODEL: Name = nm("AUTH_USER_MODEL");

/// `shop/orders` for `shop/orders/models.py` and `shop/orders/models/line.py`.
fn app(path: &str) -> &str {
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    match dir.rfind("/models") {
        Some(i) if matches!(dir.as_bytes().get(i + 7), None | Some(b'/')) => &dir[..i],
        _ => dir,
    }
}

fn is_for_models(path: &str) -> bool {
    path.ends_with("/models.py") || path.contains("/models/")
}

/// What is known without following any type, then what takes that.
pub fn find(files: &[File], own: usize, amb: &mut Ambient) {
    let module = |m: &str| files.iter().skip(own).position(|f| f.path.strip_prefix(crate::outside::TYPESHED) == Some(m)).map(|i| own + i);
    let class = |f: usize, name: &str| {
        let def = files[f].facts.defs.iter().position(|d| d.kind == Kind::Class && &*d.name == name)?;
        Some(Gid { file: f as u32, def: def as u32 })
    };
    let Some(m) = module("django/db/models/__init__.pyi") else { return };
    let (Some(model), Some(query), Some(base), Some(manager)) =
        (class(m, "Model"), class(m, "QuerySet"), class(m, "BaseManager"), class(m, "Manager"))
    else {
        return;
    };
    let mut named: FxHashMap<Name, Vec<Gid>> = FxHashMap::default();
    let ours = || files[..own].iter().enumerate().filter(|(_, f)| f.facts.py);
    for (i, f) in ours().filter(|(_, f)| is_for_models(&f.path)) {
        for (def, d) in f.facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Class && d.parent.is_none()) {
            named.entry(nm(&d.name)).or_default().push(Gid { file: i as u32, def: def as u32 });
        }
    }
    let (back, manages) = (FxHashMap::default(), FxHashMap::default());
    amb.django = Some(Django { model, queries: [query, base], manager, user: None, named, back, manages, made: FxHashSet::default() });

    let mut made: FxHashSet<Name> = [nm("id"), nm("pk")].into_iter().collect();
    let (mut manages, mut models, mut users) = (FxHashMap::<Gid, Vec<Gid>>::default(), vec![], vec![]);
    {
        let arena = Bump::new();
        let mut ev = Eval::new(files, amb, &arena);
        ev.py = true;
        let person = module("django/contrib/auth/base_user.pyi").and_then(|f| class(f, "AbstractBaseUser"));
        for (i, f) in ours() {
            for (def, d) in f.facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Class && !d.bases.is_empty()) {
                ev.start();
                let me = Gid { file: i as u32, def: def as u32 };
                let v = ev.inst(me, &[]);
                if !ev.comes_from(v, &[model]) {
                    continue;
                }
                models.push(me);
                if is_for_models(&f.path) && person.is_some_and(|p| ev.comes_from(v, &[p])) {
                    users.push(me);
                }
                let shape = d.shape.map_or(&[][..], |s| &f.facts.shapes[s as usize].members[..]);
                for x in shape.iter().filter(|m| m.ex.is_some()).filter_map(|m| m.def) {
                    let n = &f.facts.defs[x as usize].name;
                    made.extend(
                        [format!("get_{n}_display"), format!("get_next_by_{n}"), format!("get_previous_by_{n}"), format!("{n}_id")]
                            .map(|n| nm(&n)),
                    );
                }
                for e in shape.iter().filter_map(|m| m.ex) {
                    ev.start();
                    let v = ev.ex(i as u32, e);
                    let all = if let N::Union(u) = v.0 { u } else { std::slice::from_ref(&v) };
                    for v in all {
                        if let N::Inst(g, _) = *v.0
                            && (g.file as usize) < own
                            && ev.comes_from(*v, &[query, base])
                        {
                            manages.entry(g).or_default().push(me);
                        }
                    }
                }
            }
        }
    }
    let theirs = module("django/contrib/auth/models.pyi").and_then(|f| class(f, "User"));
    let dj = amb.django.as_mut().expect("just set");
    dj.made = made;
    dj.user = match users[..] {
        [one] => Some(one),
        [] => theirs,
        _ => None,
    };
    dj.manages = manages.into_iter().filter(|(_, m)| m.len() == 1).map(|(g, m)| (g, m[0])).collect();
    let mut back: FxHashMap<(Gid, Name), (Gid, bool)> = FxHashMap::default();
    let mut twice: Vec<(Gid, Name)> = vec![];
    {
        let arena = Bump::new();
        let mut ev = Eval::new(files, amb, &arena);
        ev.py = true;
        for me in models {
            for p in files[me.file as usize].facts.points.iter().filter(|p| p.from == me.def) {
                ev.start();
                if let N::Static(to) = *ev.ex(me.file, p.to).0
                    && back.insert((to, p.back), (me, p.one)).is_some()
                {
                    twice.push((to, p.back));
                }
            }
        }
    }
    twice.iter().for_each(|k| {
        back.remove(k);
    });
    amb.django.as_mut().expect("just set").back = back;
}

impl Django {
    /// The model whose objects a manager of class `g` gives, where only one has it.
    pub fn managed_by(&self, g: Gid) -> Option<Gid> {
        self.manages.get(&g).copied()
    }
}

impl<'g, 'a> Eval<'g, 'a> {
    /// Is this class only told of in part?
    pub(super) fn is_sketch(&self, g: Gid) -> bool {
        g.file as usize >= self.amb.own && crate::outside::is_sketch(&self.files[g.file as usize].path)
    }

    fn comes_from(&mut self, v: V<'a>, any: &[Gid]) -> bool {
        self.order(v, 0).iter().any(|b| matches!(*b.0, N::Inst(b, _) if any.contains(&b)))
    }

    /// The class that `"Check"` or `"api.Check"` means in file `f`.
    pub(super) fn called(&self, f: u32, whole: Name, last: Name) -> Option<Gid> {
        let dj = self.amb.django.as_ref()?;
        // Migrations speak of the classes there were.
        if self.files[f as usize].path.contains("/migrations/") {
            return None;
        }
        if whole == AUTH_USER_MODEL {
            return dj.user;
        }
        let is_class = |g: &Gid| self.def(*g).kind == Kind::Class;
        if whole == last
            && let [g] = self.export_defs(f, last)[..]
            && is_class(&g)
        {
            return Some(g);
        }
        let path = |g: &Gid| self.files[g.file as usize].path.as_str();
        let here = app(&self.files[f as usize].path);
        let fits = |g: &&Gid| {
            let app = app(path(g));
            if whole == last {
                return app == here;
            }
            nm(&format!("{}.{}", app.rsplit('/').next().unwrap_or(app), self.def(**g).name)) == whole
        };
        let mut all = dj.named.get(&last)?.iter().filter(fits);
        all.next().copied().filter(|_| all.next().is_none())
    }

    /// A manager or a query that `on` has: one of the objects of that class.
    pub(super) fn managed(&mut self, v: V<'a>, on: V<'a>) -> V<'a> {
        let Some(dj) = &self.amb.django else { return v };
        match *v.0 {
            N::Union(u) if u.iter().any(|v| matches!(v.0, N::Inst(..))) => {
                let vs = u.iter().map(|v| self.managed(*v, on)).collect();
                self.union(vs)
            }
            N::Inst(g, args) if args.iter().all(|a| *a == self.unknown || *a == self.ext) => {
                let (N::Static(m) | N::Inst(m, _)) = *on.0 else { return v };
                let me = self.inst(m, &[]);
                if self.comes_from(v, &dj.queries) && self.comes_from(me, &[dj.model]) { self.inst(g, &[me]) } else { v }
            }
            _ => v,
        }
    }

    /// `project.check_set`, `user.profile`: the way back of a reference to `g`.
    pub(super) fn way_back(&mut self, g: Gid, name: Name) -> Option<V<'a>> {
        let dj = self.amb.django.as_ref()?;
        let &(from, one) = dj.back.get(&(g, name))?;
        let me = self.inst(from, &[]);
        if one {
            return Some(me);
        }
        let class = self.v(N::Static(from));
        let v = self.member_value(class, OBJECTS);
        Some(if self.comes_from(v, &dj.queries) { v } else { self.inst(dj.manager, &[me]) })
    }

    /// Does Django give every model something like this by itself, once a field asks for it?
    pub(super) fn django_makes(&mut self, v: V<'a>, name: Name) -> bool {
        self.amb.django.as_ref().is_some_and(|dj| dj.made.contains(&name) && self.comes_from(v, &[dj.model]))
    }

    /// The model a query or a manager is about.
    pub(super) fn asked_of(&mut self, v: V<'a>) -> Option<V<'a>> {
        let dj = self.amb.django.as_ref()?;
        self.order(v, 0).iter().find_map(|b| match *b.0 {
            N::Inst(b, [m]) if dj.queries.contains(&b) && matches!(m.0, N::Inst(..)) => Some(*m),
            _ => None,
        })
    }
}
