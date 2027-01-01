//! Web addresses: who answers them, who asks for them, and what an edit leaves without an answer.

mod common;
use codescope::{answer, change, routes};
use common::Repo;

fn has(t: &str, all: &[&str]) {
    all.iter().for_each(|l| assert!(t.contains(l), "{l:?} is not in\n{t}"));
}

fn check(r: &Repo) -> String {
    answer::check(&change::check(&r.0, None, None).unwrap(), false)
}

const SHOP: &[(&str, &str)] = &[
    (
        "api/main.py",
        "from fastapi import FastAPI\nfrom api.config import settings\nfrom api.orders import router\n\napp = FastAPI()\napp.include_router(router, prefix=settings.PREFIX)\n",
    ),
    ("api/config.py", "class Settings:\n    PREFIX: str = \"/api/v1\"\n\n\nsettings = Settings()\n"),
    (
        "api/orders.py",
        "from fastapi import APIRouter\n\nrouter = APIRouter(prefix=\"/orders\")\n\n\n@router.get(\"/\")\ndef all_orders():\n    return []\n\n\n@router.get(\"/{order_id}\")\ndef one_order(order_id: int):\n    return order_id\n\n\n@router.post(\"/{order_id}/pay\")\ndef pay(order_id: int):\n    return order_id\n",
    ),
    ("web/package.json", "{ \"dependencies\": {} }"),
    (
        "web/src/orders.ts",
        "const BASE = 'https://shop.example'\nexport const load = (id: number) => fetch(`${BASE}/api/v1/orders/${id}`)\nexport function pay(id: number) {\n  return fetch('/api/v1/orders/' + id + '/pay', { method: 'POST' })\n}\nexport const settle = (id: number) => fetch(`/api/v1/orders/${id}/pay?now=1`, { method: 'POST' })\n",
    ),
];

#[test]
fn an_address_is_put_together_and_who_asks_for_it_is_known() {
    let r = Repo::with(SHOP);
    let t = routes::routes(&r.load(), "", false);
    has(
        &t,
        &[
            "GET /api/v1/orders  -> api/orders.py:7 all_orders",
            "GET /api/v1/orders/{order_id}  -> api/orders.py:12 one_order   (asked for in 1 place)",
            "POST /api/v1/orders/{order_id}/pay  -> api/orders.py:17 pay",
        ],
    );
    let t = routes::routes(&r.load(), "POST /api/v1/orders/7/pay", false);
    has(&t, &["1 route that fit", "asked for at web/src/orders.ts:6: export const settle"]);
    assert!(routes::routes(&r.load(), "/api/v1/ordrs", false).contains("Nearest: GET /api/v1/orders"));
}

#[test]
fn check_says_who_still_asks_for_an_address_that_is_gone() {
    let r = Repo::with(SHOP);
    let path = r.0.join("api/orders.py");
    let was = std::fs::read_to_string(&path).unwrap();
    r.write("api/orders.py", &was.replace("/{order_id}/pay", "/{order_id}/payment"));
    let t = check(&r);
    has(
        &t,
        &["NEEDS A LOOK", "web/src/orders.ts:6", "asks for POST /api/v1/orders/{}/pay, and `POST /api/v1/orders/{order_id}/pay` is gone"],
    );
    has(&t, &["nearest is POST /api/v1/orders/{order_id}/payment"]);
    // The same address with another method.
    r.write("api/orders.py", &was.replace("@router.post", "@router.put"));
    has(&check(&r), &["there is PUT /api/v1/orders/{order_id}/pay"]);
    // What stands before all of them.
    r.write("api/orders.py", &was);
    r.write("api/config.py", "class Settings:\n    PREFIX: str = \"/api/v2\"\n\n\nsettings = Settings()\n");
    r.write("api/main.py", &std::fs::read_to_string(r.0.join("api/main.py")).unwrap().replace("settings.PREFIX", "\"/api/v2\""));
    has(&check(&r), &["web/src/orders.ts:2", "web/src/orders.ts:6"]);
    // Nothing of it changes: another name for the function, and a comment.
    r.git(&["checkout", "-q", "--", "."]);
    r.write("api/orders.py", &was.replace("def pay(", "def pay_now("));
    assert!(!check(&r).contains("asks for"));
}

#[test]
fn check_says_when_an_edit_asks_for_what_nothing_answers() {
    let r = Repo::with(SHOP);
    let was = std::fs::read_to_string(r.0.join("web/src/orders.ts")).unwrap();
    r.write("web/src/orders.ts", &format!("{was}export const cancel = (id: number) => fetch(`/api/v1/orders/${{id}}/cancel`)\n"));
    has(&check(&r), &["web/src/orders.ts:7", "asks for GET /api/v1/orders/{}/cancel, which no route here answers"]);
    // Somebody else's.
    r.write("web/src/orders.ts", &format!("{was}export const other = () => fetch('/maps/v1/tiles')\n"));
    assert!(!check(&r).contains("asks for"));
}

/// The same two addresses in every framework.
#[test]
fn frameworks_say_it_in_their_own_way() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "express",
            &[
                (
                    "app.js",
                    "const express = require('express')\nconst users = require('./users')\nconst app = express()\napp.use('/api/users', users)\n",
                ),
                (
                    "users.js",
                    "const router = require('express').Router()\nfunction list(req, res) {}\nfunction save(req, res) {}\nrouter.route('/').get(list)\nrouter.post('/:id', save)\nmodule.exports = router\n",
                ),
            ],
        ),
        (
            "fastify",
            &[(
                "app.js",
                "const app = require('fastify')()\nfunction list() {}\nfunction save() {}\nasync function users(f) {\n  f.get('/', { schema: {} }, list)\n  f.route({ method: 'POST', url: '/:id', handler: save })\n}\napp.register(users, { prefix: '/api/users' })\n",
            )],
        ),
        (
            "nest",
            &[
                ("main.ts", "app.setGlobalPrefix('api')\n"),
                (
                    "users.ts",
                    "import { Controller, Get, Post } from '@nestjs/common'\n@Controller('users')\nexport class Users {\n  @Get()\n  list() {}\n  @Post(':id')\n  save() {}\n}\n",
                ),
            ],
        ),
        (
            "next",
            &[
                ("package.json", "{ \"dependencies\": { \"next\": \"16\" } }"),
                ("app/(all)/api/users/route.ts", "export async function GET() { return list() }\nfunction list() {}\n"),
                ("app/(all)/api/users/[id]/route.ts", "export const POST = async () => save()\nfunction save() {}\n"),
            ],
        ),
        (
            "flask",
            &[(
                "app.py",
                "from flask import Blueprint, Flask\nbp = Blueprint('u', __name__, url_prefix='/users')\n\n@bp.route('/')\ndef list(): ...\n\n@bp.route('/<int:id>', methods=['POST'])\ndef save(id): ...\n\napp = Flask(__name__)\napp.register_blueprint(bp, url_prefix='/api/users')\n",
            )],
        ),
        (
            "django",
            &[
                ("site/urls.py", "from django.urls import include, path\nurlpatterns = [path('api/', include('users.urls'))]\n"),
                (
                    "users/urls.py",
                    "from django.urls import path, re_path\nfrom users import views\nurlpatterns = [\n    path('users/', views.list),\n    re_path(r'^users/(?P<id>[^/]+)/$', views.Save.as_view()),\n]\n",
                ),
                ("users/views.py", "def list(request): ...\n\nclass Save: ...\n"),
            ],
        ),
        (
            "spring",
            &[(
                "src/main/java/a/Users.java",
                "package a;\n@RestController\n@RequestMapping(\"/api/users\")\npublic class Users {\n  @GetMapping\n  public String list() { return \"\"; }\n  @PostMapping(value = \"/{id}\")\n  public String save(@PathVariable String id) { return id; }\n}\n",
            )],
        ),
        (
            "aspnet",
            &[(
                "Users.cs",
                "namespace A;\n[ApiController, Route(\"api/[controller]\")]\npublic class UsersController {\n  [HttpGet]\n  public string list() { return \"\"; }\n  [HttpPost(\"{id}\")]\n  public string save(string id) { return id; }\n}\n",
            )],
        ),
        (
            "gin",
            &[
                ("go.mod", "module a\n\ngo 1.24\n"),
                (
                    "main.go",
                    "package main\n\nimport \"a/users\"\n\nfunc main() {\n\tr := gin.Default()\n\tv := r.Group(\"/api\")\n\tusers.Register(v)\n}\n",
                ),
                (
                    "users/users.go",
                    "package users\n\nfunc list() {}\nfunc save() {}\n\nfunc Register(r *gin.RouterGroup) {\n\tg := r.Group(\"/users\")\n\tg.GET(\"/\", list)\n\tg.POST(\"/:id\", save)\n}\n",
                ),
            ],
        ),
        (
            "net/http",
            &[
                ("go.mod", "module a\n\ngo 1.24\n"),
                (
                    "main.go",
                    "package main\n\nimport \"net/http\"\n\nfunc list(w http.ResponseWriter, r *http.Request) {}\nfunc save(w http.ResponseWriter, r *http.Request) {}\n\nfunc main() {\n\tmux := http.NewServeMux()\n\tmux.HandleFunc(\"GET /api/users\", list)\n\tmux.HandleFunc(\"POST /api/users/{id}\", save)\n}\n",
                ),
            ],
        ),
        (
            "laravel",
            &[
                (
                    "routes/api.php",
                    "<?php\nuse App\\Users;\nRoute::prefix('users')->group(function () {\n    Route::get('/', [Users::class, 'list']);\n    Route::post('{id}', 'Users@save');\n});\n",
                ),
                (
                    "app/Users.php",
                    "<?php\nnamespace App;\nclass Users {\n    public function list() {}\n    public function save($id) {}\n}\n",
                ),
                ("composer.json", "{ \"autoload\": { \"psr-4\": { \"App\\\\\": \"app/\" } } }"),
            ],
        ),
        (
            "axum",
            &[
                ("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
                ("src/main.rs", "mod users;\nfn main() {\n    let app = Router::new().nest(\"/api\", users::router());\n}\n"),
                (
                    "src/users.rs",
                    "async fn list() {}\nasync fn save() {}\npub fn router() -> Router {\n    Router::new().route(\"/users\", get(list)).route(\"/users/{id}\", post(save))\n}\n",
                ),
            ],
        ),
        (
            "actix",
            &[
                ("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
                (
                    "src/main.rs",
                    "#[get(\"\")]\nasync fn list() {}\n#[post(\"/{id}\")]\nasync fn save() {}\nfn all(cfg: &mut ServiceConfig) {\n    cfg.service(web::scope(\"/api/users\").service(list).service(save));\n}\nfn main() {}\n",
                ),
            ],
        ),
    ];
    for (name, files) in cases {
        let t = routes::routes(&Repo::with(files).load(), "", false);
        let line = |verb: &str, end: &str, to: &str| {
            let ok = t.lines().any(|l| {
                let mut w = l.split_whitespace();
                let (v, p) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
                let p = p.trim_end_matches('/');
                let hole = p.rsplit('/').next().unwrap_or("");
                let fits = if end.is_empty() { p == "/api/users" } else { p.starts_with("/api/users/") && hole.contains([':', '{', '<']) };
                (v == verb || v == "ANY") && fits && l.to_lowercase().contains(to)
            });
            assert!(ok, "{name}: {verb} {end} to {to} is not in\n{t}");
        };
        // Next.js names its handlers after the method.
        let (list, save) = if *name == "next" { ("get", "post") } else { ("list", "save") };
        line("GET", "", list);
        line("POST", "id", save);
    }
}

/// What real projects do beyond the first page of a framework's guide.
#[test]
fn addresses_are_followed_through_what_projects_make_of_a_framework() {
    let cases: &[(&str, &[(&str, &str)], &[&str])] = &[
        (
            "asp.net, attributes of its own and a controller others are based on",
            &[
                (
                    "Http.cs",
                    "using System;\nnamespace A {\n  public static class Paths { public const string Api = \"/api/\"; public const string Item = \"items\"; }\n  public class ApiRouteAttribute : RouteAttribute {\n    public ApiRouteAttribute(string template) : base($\"{Paths.Api}v{{version:apiVersion}}/{template.TrimStart('/')}\") { }\n  }\n  public class RestDeleteByIdAttribute : HttpDeleteAttribute {\n    public RestDeleteByIdAttribute() : base(\"{id:int}\") { }\n  }\n  public class RestGetByIdAttribute : Attribute, IActionHttpMethodProvider {\n    public IEnumerable<string> HttpMethods => new[] { \"GET\" };\n    public string Template => \"{id:int}\";\n  }\n}\n",
                ),
                (
                    "Base.cs",
                    "namespace A {\n  public abstract class RestController : Controller {\n    [RestGetById]\n    public string One(int id) { return \"\"; }\n  }\n}\n",
                ),
                (
                    "Items.cs",
                    "namespace A {\n  [ApiVersion(\"2.0\")]\n  [ApiRoute(Paths.Item)]\n  public class ItemsController : RestController {\n    [RestDeleteById]\n    public string Gone(int id) { return \"\"; }\n  }\n}\n",
                ),
            ],
            &[
                "DELETE /api/v2/items/{id:int}  -> Items.cs:6 ItemsController.Gone",
                "GET /api/v2/items/{id:int}  -> Base.cs:4 RestController.One",
            ],
        ),
        (
            "jax-rs, methods of an abstract class",
            &[
                (
                    "src/a/Base.java",
                    "package a;\npublic abstract class Base<T> {\n  @GET\n  @Path(\"{id}\")\n  public T one(@PathParam(\"id\") long id) { return null; }\n  @POST\n  public T add(T t) { return t; }\n}\n",
                ),
                ("src/a/Simple.java", "package a;\npublic abstract class Simple<T> extends Base<T> {}\n"),
                ("src/a/Cars.java", "package a;\n@Path(\"cars\")\npublic class Cars extends Simple<String> {}\n"),
            ],
            &["GET /cars/{id}  -> src/a/Base.java:5 Base.one", "POST /cars  -> src/a/Base.java:7 Base.add"],
        ),
        (
            "go, groups in functions, closures and chains",
            &[
                ("go.mod", "module a\n\ngo 1.22\n"),
                ("names.go", "package main\n\nconst UserID = \"user_id\"\n"),
                (
                    "main.go",
                    "package main\n\nimport \"fmt\"\n\nfunc list() {}\nfunc one() {}\nfunc save() {}\nfunc drop() {}\nfunc guard() {}\n\nfunc main() {\n\tm := NewRouter()\n\taddAll := func() {\n\t\tm.Combo(\"/{id}\").Get(one).\n\t\t\tDelete(guard, drop)\n\t}\n\tm.Route(\"/v1\", func(m Router) {\n\t\tsetup(m)\n\t\tm.Group(\"/teams\", addAll, guard)\n\t\tm.Group(\"/orgs\", func() {\n\t\t\tm.Group(\"/rules\", addAll)\n\t\t}, guard)\n\t})\n}\n\nfunc setup(m Router) {\n\tm.Route(\"/users\", func(m Router) {\n\t\tm.Get(\"/\", list)\n\t\tm.Post(fmt.Sprintf(\"/{%s}\", UserID), save)\n\t})\n}\n",
                ),
            ],
            &[
                "GET /v1/teams/{id}  -> main.go:6 one",
                "DELETE /v1/orgs/rules/{id}  -> main.go:8 drop",
                "GET /v1/users  -> main.go:5 list",
                "POST /v1/users/{UserID}  -> main.go:7 save",
            ],
        ),
        (
            "go, a table of routes, and beego",
            &[
                ("go.mod", "module a\n\ngo 1.22\n"),
                (
                    "main.go",
                    "package main\n\ntype route struct{ Method, Path string; H func() }\n\ntype Api struct{}\n\nfunc (a *Api) Login() {}\nfunc list() {}\n\nfunc main() {\n\tapi := router.PathPrefix(\"/api\").Subrouter()\n\troutes := map[string]route{\n\t\t\"list\": {\"GET\", \"/users\", list},\n\t}\n\tfor _, r := range routes {\n\t\tapi.Methods(r.Method).Path(r.Path).Handler(r.H)\n\t}\n\tweb.Router(\"/api/login\", &Api{}, \"POST:Login\")\n}\n",
                ),
            ],
            &["GET /api/users  -> main.go:8 list", "POST /api/login  -> main.go:7 Api.Login"],
        ),
        (
            "django rest framework, routers in routers and actions",
            &[
                (
                    "urls.py",
                    "from django.urls import include, path\nfrom rest_framework_nested import routers\nfrom views import Shops, Orders\n\nrouter = routers.DefaultRouter()\nrouter.register('shops', Shops)\norders = routers.NestedSimpleRouter(router, 'shops', lookup='shop')\norders.register('orders', Orders)\nurlpatterns = [path('api/', include(router.urls)), path('api/', include(orders.urls))]\n",
                ),
                (
                    "views.py",
                    "class Shops(ModelViewSet):\n    pass\n\n\nclass Orders(ModelViewSet):\n    @action(detail=True, methods=['POST'], url_path='pay-now')\n    def pay(self, request): ...\n\n    @action(detail=False)\n    def late(self, request): ...\n",
                ),
            ],
            &[
                "ANY /api/shops/{pk}/  -> views.py:1 Shops",
                "ANY /api/shops/{shop_pk}/orders/  -> views.py:5 Orders",
                "POST /api/shops/{shop_pk}/orders/{pk}/pay-now/  -> views.py:7 Orders.pay",
                "GET /api/shops/{shop_pk}/orders/late/  -> views.py:10 Orders.late",
            ],
        ),
        (
            "flask-restful",
            &[(
                "app.py",
                "from flask_restful import Api, Resource\n\napi = Api(app)\n\n\nclass User(Resource):\n    def get(self, id): ...\n\n    def delete(self, id): ...\n\n\napi.add_resource(User, '/users/<id>', '/me')\n",
            )],
            &["GET /users/<id>  -> app.py:7 User.get", "DELETE /me  -> app.py:9 User.delete"],
        ),
        (
            "nest, versions, and two programs side by side",
            &[
                (
                    "apps/api/src/main.ts",
                    "const app = await NestFactory.create(AppModule)\napp.setGlobalPrefix('api')\napp.enableVersioning({ type: VersioningType.URI, defaultVersion: '1' })\n",
                ),
                ("apps/jobs/src/main.ts", "const app = await NestFactory.create(AppModule)\napp.setGlobalPrefix('jobs')\n"),
                (
                    "apps/api/src/users.ts",
                    "@Controller('users')\nexport class Users {\n  @Get()\n  list() {}\n  @Version('2')\n  @Get(['all'])\n  all() {}\n}\n@Controller({ path: 'health', version: VERSION_NEUTRAL })\nexport class Health {\n  @Get()\n  up() {}\n}\n",
                ),
                ("apps/jobs/src/run.ts", "@Controller('run')\nexport class Run {\n  @Post()\n  go() {}\n}\n"),
            ],
            &[
                "GET /api/v1/users  -> apps/api/src/users.ts:4 Users.list",
                "GET /api/v2/users/all  -> apps/api/src/users.ts:7 Users.all",
                "GET /api/health  -> apps/api/src/users.ts:12 Health.up",
                "POST /jobs/run  -> apps/jobs/src/run.ts:4 Run.go",
            ],
        ),
        (
            "axum, a mount in a mount, and utoipa",
            &[
                ("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
                (
                    "src/main.rs",
                    "mod users;\n\nfn app() -> Router {\n    Router::new().nest(\"/api\", Router::new().nest(\"/users\", users::service()))\n}\n\nfn docs() -> Router {\n    OpenApiRouter::new().routes(routes!(users::gone))\n}\n",
                ),
                (
                    "src/users.rs",
                    "pub fn service() -> Router {\n    Router::new().route(\"/{id}\", get(one))\n}\n\nasync fn one() {}\n\n#[utoipa::path(delete, path = \"/api/old/{id}\")]\npub async fn gone() {}\n",
                ),
            ],
            &["GET /api/users/{id}  -> src/users.rs:5 one", "DELETE /api/old/{id}  -> src/users.rs:8 gone"],
        ),
        (
            "hono, one chain",
            &[
                (
                    "app.ts",
                    "import { Hono } from 'hono'\nimport users from './users'\nconst app = new Hono<{ Variables: { a: string } }>().basePath('/api').route('/users', users)\nexport default app\n",
                ),
                (
                    "users.ts",
                    "import { Hono } from 'hono'\nfunction list() {}\nconst users = new Hono().use(auth).get('/', list)\nexport default users\n",
                ),
            ],
            &["GET /api/users  -> users.ts:2 list"],
        ),
        (
            "spring in kotlin, several addresses",
            &[(
                "src/main/kotlin/Users.kt",
                "@RestController\n@RequestMapping(\"api\", produces = [\"application/json\"])\nclass Users {\n  @GetMapping(value = [\"/users\", \"/people\"])\n  fun list(): String = \"\"\n}\n",
            )],
            &["GET /api/users  -> src/main/kotlin/Users.kt:5 Users.list", "GET /api/people  -> src/main/kotlin/Users.kt:5 Users.list"],
        ),
    ];
    let mut wrong = String::new();
    for (name, files, want) in cases {
        let r = Repo::with(files);
        let t = routes::routes(&r.load(), "", true);
        for l in want.iter().filter(|l| !t.contains(**l)) {
            wrong += &format!("{name}: {l:?} is not in\n{t}\n");
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}
