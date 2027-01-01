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
    all_say(cases);
}

/// Frameworks beyond the first dozen, each as its own guide writes it.
#[test]
fn more_frameworks_say_it_in_their_own_way() {
    let cases: &[(&str, &[(&str, &str)], &[&str])] = &[
        (
            "rails",
            &[
                (
                    "config/routes.rb",
                    "Rails.application.routes.draw do\n  root 'pages#home'\n  get '/about', to: 'pages#about'\n  namespace :admin do\n    resources :users, only: %i[index destroy] do\n      member { post :ban }\n      collection do\n        get 'search'\n      end\n    end\n  end\n  resources :shops, only: [:show] do\n    resources :orders, only: [:create], shallow: true\n  end\n  scope '/v2', module: 'two' do\n    resource :profile, only: :update\n  end\nend\n",
                ),
                (
                    "app/controllers/pages_controller.rb",
                    "class PagesController < ApplicationController\n  def home\n  end\n\n  def about\n  end\nend\n",
                ),
                (
                    "app/controllers/admin/users_controller.rb",
                    "module Admin\n  class UsersController < ApplicationController\n    def index\n    end\n\n    def destroy\n    end\n\n    def ban\n    end\n\n    def search\n    end\n  end\nend\n",
                ),
                ("app/controllers/shops_controller.rb", "class ShopsController < ApplicationController\n  def show\n  end\nend\n"),
                ("app/controllers/orders_controller.rb", "class OrdersController < ApplicationController\n  def create\n  end\nend\n"),
                (
                    "app/controllers/two/profiles_controller.rb",
                    "class Two::ProfilesController < ApplicationController\n  def update\n  end\nend\n",
                ),
            ],
            &[
                "GET /about  -> app/controllers/pages_controller.rb:5",
                "GET /admin/users  -> app/controllers/admin/users_controller.rb:3",
                "DELETE /admin/users/:id  -> app/controllers/admin/users_controller.rb:6",
                "POST /admin/users/:id/ban  -> app/controllers/admin/users_controller.rb:9",
                "GET /admin/users/search  -> app/controllers/admin/users_controller.rb:12",
                "GET /shops/:id  -> app/controllers/shops_controller.rb:2",
                "POST /shops/:shop_id/orders  -> app/controllers/orders_controller.rb:2",
                "PATCH|PUT /v2/profile  -> app/controllers/two/profiles_controller.rb:2",
            ],
        ),
        (
            "nitro and nuxt",
            &[
                ("package.json", "{ \"dependencies\": { \"nuxt\": \"4\" } }"),
                ("server/api/users/[id].get.ts", "export default defineEventHandler((event) => event)\n"),
                ("server/routes/health.ts", "export default defineEventHandler(() => 'ok')\n"),
            ],
            &["GET /api/users/:id  -> server/api/users/[id].get.ts", "ANY /health  -> server/routes/health.ts"],
        ),
        (
            "astro",
            &[
                ("package.json", "{ \"dependencies\": { \"astro\": \"6\" } }"),
                ("src/pages/api/users.ts", "export const GET = () => new Response('')\nexport async function POST() {}\n"),
            ],
            &["GET /api/users  -> src/pages/api/users.ts:1", "POST /api/users  -> src/pages/api/users.ts:2"],
        ),
        (
            "medusa",
            &[
                ("package.json", "{ \"dependencies\": { \"@medusajs/medusa\": \"2\" } }"),
                ("src/api/store/users/[id]/route.ts", "export async function GET(req, res) {}\n"),
            ],
            &["GET /store/users/:id  -> src/api/store/users/[id]/route.ts:1"],
        ),
        (
            "tsoa",
            &[(
                "src/users.ts",
                "import { Controller, Get, Path, Post, Route } from 'tsoa'\n@Route('users')\nexport class UsersController extends Controller {\n  @Get('{userId}')\n  public async one(@Path() userId: number) {}\n  @Post()\n  public async add() {}\n}\n",
            )],
            &["GET /users/{userId}  -> src/users.ts:5 UsersController.one", "POST /users  -> src/users.ts:7 UsersController.add"],
        ),
        (
            "hono with a description",
            &[(
                "src/app.ts",
                "import { OpenAPIHono, createRoute } from '@hono/zod-openapi'\nconst one = createRoute({ method: 'get', path: '/users/{id}', responses: {} })\nconst app = new OpenAPIHono()\napp.openapi(one, (c) => c.json({}))\nexport default app\n",
            )],
            &["GET /users/{id}  -> src/app.ts"],
        ),
        (
            "koa, routes with names",
            &[(
                "app.js",
                "const Router = require('@koa/router')\nconst router = new Router({ prefix: '/api' })\nasync function one(ctx) {}\nrouter.get('user', '/users/:id', one)\n",
            )],
            &["GET /api/users/:id  -> app.js:3 one"],
        ),
        (
            "webflux",
            &[
                (
                    "src/main/java/a/Routes.java",
                    "package a;\n\n@Configuration\npublic class Routes {\n  @Bean\n  public RouterFunction<ServerResponse> all(UserHandler handler) {\n    return route()\n        .GET(\"/users/{id}\", handler::one)\n        .POST(\"/users\", accept(APPLICATION_JSON), handler::add)\n        .build();\n  }\n}\n",
                ),
                (
                    "src/main/java/a/UserHandler.java",
                    "package a;\n\npublic class UserHandler {\n  public Mono<ServerResponse> one(ServerRequest r) { return null; }\n  public Mono<ServerResponse> add(ServerRequest r) { return null; }\n}\n",
                ),
            ],
            &[
                "GET /users/{id}  -> src/main/java/a/UserHandler.java:4 UserHandler.one",
                "POST /users  -> src/main/java/a/UserHandler.java:5 UserHandler.add",
            ],
        ),
        (
            "javalin",
            &[(
                "src/main/java/a/App.java",
                "package a;\n\nimport io.javalin.Javalin;\n\npublic class App {\n  public static void main(String[] args) {\n    Javalin app = Javalin.create();\n    app.get(\"/users/{id}\", App::one);\n    app.routes(() -> {\n      path(\"/api\", () -> {\n        post(\"/users\", App::add);\n      });\n    });\n  }\n  static void one(Context c) {}\n  static void add(Context c) {}\n}\n",
            )],
            &["GET /users/{id}  -> src/main/java/a/App.java:15 App.one", "POST /api/users  -> src/main/java/a/App.java:16 App.add"],
        ),
        (
            "micronaut",
            &[(
                "src/main/java/a/Users.java",
                "package a;\nimport io.micronaut.http.annotation.*;\n@Controller(\"/users\")\npublic class Users {\n  @Get(\"/{id}\")\n  public String one(Long id) { return \"\"; }\n  @Post\n  public String add(@Body String b) { return b; }\n}\n",
            )],
            &["GET /users/{id}  -> src/main/java/a/Users.java:6 Users.one", "POST /users  -> src/main/java/a/Users.java:8 Users.add"],
        ),
        (
            "ktor",
            &[(
                "src/main/kotlin/App.kt",
                "package a\nimport io.ktor.server.routing.*\nfun Application.module() {\n  routing {\n    route(\"/api\") {\n      get(\"/users/{id}\") { call.respondText(\"\") }\n      route(\"/shops\") {\n        post { call.respondText(\"\") }\n      }\n    }\n  }\n}\n",
            )],
            &["GET /api/users/{id}  -> src/main/kotlin/App.kt", "POST /api/shops  -> src/main/kotlin/App.kt"],
        ),
        (
            "wordpress",
            &[(
                "plugin.php",
                "<?php\nadd_action('rest_api_init', function () {\n  register_rest_route('shop/v1', '/users/(?P<id>\\d+)', array(\n    'methods' => 'GET',\n    'callback' => 'shop_one',\n  ));\n});\nfunction shop_one($r) {}\n",
            )],
            &["GET /wp-json/shop/v1/users/", "-> plugin.php:8 shop_one"],
        ),
        (
            "slim",
            &[
                (
                    "public/index.php",
                    "<?php\nuse App\\UserAction;\nuse Slim\\Factory\\AppFactory;\n\n$app = AppFactory::create();\n$app->group('/api', function ($group) {\n    $group->get('/users/{id}', UserAction::class . ':one');\n});\n$app->run();\n",
                ),
                ("src/UserAction.php", "<?php\nnamespace App;\nclass UserAction {\n    public function one($req, $res) {}\n}\n"),
                ("composer.json", "{ \"autoload\": { \"psr-4\": { \"App\\\\\": \"src/\" } } }"),
            ],
            &["GET /api/users/{id}  -> src/UserAction.php:4 UserAction.one"],
        ),
        (
            "codeigniter",
            &[
                (
                    "app/Config/Routes.php",
                    "<?php\n\nuse CodeIgniter\\Router\\RouteCollection;\n\n$routes->group('api', static function ($routes) {\n    $routes->get('users/(:num)', 'Users::one/$1');\n});\n",
                ),
                (
                    "app/Controllers/Users.php",
                    "<?php\nnamespace App\\Controllers;\nclass Users extends BaseController {\n    public function one($id) {}\n}\n",
                ),
            ],
            &["GET /api/users/{}  -> app/Controllers/Users.php:4 Users.one"],
        ),
        (
            "tornado",
            &[(
                "app.py",
                "import tornado.web\n\n\nclass UserHandler(tornado.web.RequestHandler):\n    def get(self, id): ...\n\n\napp = tornado.web.Application([\n    (r\"/users/([0-9]+)\", UserHandler),\n])\n",
            )],
            &["/users/", "-> app.py:5 UserHandler.get"],
        ),
        (
            "falcon",
            &[(
                "app.py",
                "import falcon\n\n\nclass User:\n    def on_get(self, req, resp, id): ...\n\n    def on_delete(self, req, resp, id): ...\n\n\napp = falcon.App()\napp.add_route('/users/{id}', User())\n",
            )],
            &["GET /users/{id}  -> app.py:5 User.on_get", "DELETE /users/{id}  -> app.py:7 User.on_delete"],
        ),
        (
            "django-ninja",
            &[
                ("urls.py", "from django.urls import path\nfrom api import api\nurlpatterns = [path('api/', api.urls)]\n"),
                ("api.py", "from ninja import NinjaAPI\nfrom users import router\n\napi = NinjaAPI()\napi.add_router('/users/', router)\n"),
                ("users.py", "from ninja import Router\n\nrouter = Router()\n\n\n@router.get('/{id}')\ndef one(request, id: int): ...\n"),
            ],
            &["GET /api/users/{id}  -> users.py:7 one"],
        ),
        (
            "sanic",
            &[(
                "app.py",
                "from sanic import Blueprint, Sanic\n\nbp = Blueprint('users', url_prefix='/users')\n\n\n@bp.get('/<id:int>')\nasync def one(request, id): ...\n\n\napp = Sanic('a')\napp.blueprint(bp)\n",
            )],
            &["GET /users/<id:int>  -> app.py:7 one"],
        ),
        (
            "litestar",
            &[(
                "app.py",
                "from litestar import Controller, Litestar, get, post\n\n\nclass Users(Controller):\n    path = '/users'\n\n    @get('/{id:int}')\n    async def one(self, id: int) -> str: ...\n\n    @post()\n    async def add(self) -> str: ...\n\n\napp = Litestar(route_handlers=[Users])\n",
            )],
            &["GET /users/{id:int}  -> app.py:8 Users.one", "POST /users  -> app.py:11 Users.add"],
        ),
        (
            "poem",
            &[
                ("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
                (
                    "src/main.rs",
                    "struct Api;\n\n#[OpenApi]\nimpl Api {\n    #[oai(path = \"/users/:id\", method = \"get\")]\n    async fn one(&self, id: Path<i64>) -> PlainText<String> { todo!() }\n}\n\nfn main() {}\n",
                ),
            ],
            &["GET /users/:id  -> src/main.rs:6"],
        ),
        (
            "fastendpoints",
            &[(
                "One.cs",
                "using FastEndpoints;\nnamespace A;\npublic class One : Endpoint<Req, Res> {\n  public override void Configure() {\n    Get(\"/users/{id}\");\n    AllowAnonymous();\n  }\n  public override async Task HandleAsync(Req r, CancellationToken c) { }\n}\n",
            )],
            &["GET /users/{id}  -> One.cs"],
        ),
        (
            "laravel, a controller for a group and resources",
            &[
                (
                    "routes/web.php",
                    "<?php\nuse App\\Users;\nuse App\\Shops;\nRoute::controller(Users::class)->prefix('users')->group(function () {\n    Route::get('/{id}', 'one');\n});\nRoute::resources(['shops' => Shops::class]);\n",
                ),
                ("app/Users.php", "<?php\nnamespace App;\nclass Users {\n    public function one($id) {}\n}\n"),
                (
                    "app/Shops.php",
                    "<?php\nnamespace App;\nclass Shops {\n    public function index() {}\n    public function destroy($id) {}\n}\n",
                ),
                ("composer.json", "{ \"autoload\": { \"psr-4\": { \"App\\\\\": \"app/\" } } }"),
            ],
            &[
                "GET /users/{id}  -> app/Users.php:4 Users.one",
                "GET /shops  -> app/Shops.php:4 Shops.index",
                "DELETE /shops/{id}  -> app/Shops.php:5 Shops.destroy",
            ],
        ),
        (
            "grpc gateway",
            &[
                (
                    "proto/users.proto",
                    "syntax = \"proto3\";\nimport \"google/api/annotations.proto\";\n// Users\nservice UserService {\n  rpc Get(Id) returns (User) {\n    option (google.api.http).get = \"/v1/users/{id}\";\n  }\n  rpc Create(User) returns (User) {\n    option (google.api.http) = {\n      post: \"/v1/users\"\n      body: \"*\"\n      additional_bindings { put: \"/v1/users/new\" body: \"*\" }\n    };\n  }\n}\n",
                ),
                ("go.mod", "module a\n\ngo 1.24\n"),
                (
                    "users/server.go",
                    "package users\n\ntype UserServer struct{}\n\nfunc (s *UserServer) Get(id int) int { return id }\n\nfunc (s *UserServer) Create(id int) int { return id }\n",
                ),
            ],
            &[
                "GET /v1/users/{id}  -> users/server.go:5 UserServer.Get",
                "POST /v1/users  -> users/server.go:7 UserServer.Create",
                "PUT /v1/users/new  -> users/server.go:7 UserServer.Create",
            ],
        ),
        (
            "next, what another file has",
            &[
                ("package.json", "{ \"dependencies\": { \"next\": \"16\" } }"),
                ("app/api/users/route.ts", "import { GET, POST } from '../../../lib/users'\n\nexport { GET, POST }\n"),
                ("app/api/shops/route.ts", "export { GET } from '../../../lib/users'\n"),
                ("lib/users.ts", "export const GET = async () => 1\nexport async function POST() {}\n"),
            ],
            &["GET /api/users  -> lib/users.ts:1 GET", "POST /api/users  -> lib/users.ts:2 POST", "GET /api/shops  -> lib/users.ts:1 GET"],
        ),
        (
            "go, a constant alone",
            &[
                ("go.mod", "module a\n\ngo 1.24\n"),
                (
                    "users.go",
                    "package a\n\nconst UsersPath = \"/users\"\n\ntype H struct{}\n\nfunc (h *H) list() {}\n\nfunc (h *H) Set(r *Router) {\n\tr.GET(UsersPath, h.list)\n}\n",
                ),
            ],
            &["GET /users  -> users.go:7 H.list"],
        ),
        (
            "a contract",
            &[(
                "contract.ts",
                "export const getUser = {\n  responseSchema: z.object({}),\n  method: 'get' as const,\n  path: '/users/:id',\n}\n",
            )],
            &["GET /users/:id  -> contract.ts:1 getUser"],
        ),
        (
            "nextcloud",
            &[
                (
                    "apps/share/appinfo/routes.php",
                    "<?php\nreturn [\n  'resources' => [ 'Links' => ['url' => '/links'] ],\n  'routes' => [\n    ['name' => 'Page#showShare', 'url' => '/s/{token}', 'verb' => 'GET'],\n  ],\n  'ocs' => [\n    ['root' => '/cloud', 'name' => 'Page#all', 'url' => '/all', 'verb' => 'GET'],\n  ],\n];\n",
                ),
                (
                    "apps/share/lib/Controller/PageController.php",
                    "<?php\nnamespace OCA\\Share\\Controller;\nclass PageController {\n  public function showShare($token) {}\n  public function all() {}\n  #[ApiRoute(verb: 'POST', url: '/api/v1/new')]\n  public function add() {}\n}\n",
                ),
            ],
            &[
                "GET /index.php/apps/share/s/{token}  -> apps/share/lib/Controller/PageController.php:4 PageController.showShare",
                "GET /ocs/v2.php/cloud/all  -> apps/share/lib/Controller/PageController.php:5 PageController.all",
                "POST /ocs/v2.php/apps/share/api/v1/new  -> apps/share/lib/Controller/PageController.php:7 PageController.add",
                "DELETE /index.php/apps/share/links/{id}",
            ],
        ),
    ];
    all_say(cases);
}

/// An edit of the table of a Rails application is an edit of addresses.
#[test]
fn check_follows_a_rails_table() {
    let table = "Rails.application.routes.draw do\n  resources :users, only: [:show, :destroy]\nend\n";
    let r = Repo::with(&[
        ("config/routes.rb", table),
        (
            "app/controllers/users_controller.rb",
            "class UsersController < ApplicationController\n  def show\n  end\n\n  def destroy\n  end\nend\n",
        ),
        ("web/package.json", "{ \"dependencies\": {} }"),
        ("web/src/users.ts", "export const drop = (id: number) => fetch(`/users/${id}`, { method: 'DELETE' })\n"),
    ]);
    r.write("config/routes.rb", &table.replace(", :destroy", ""));
    has(&check(&r), &["web/src/users.ts:1", "DELETE /users/"]);
    r.write("config/routes.rb", &table.replace("only: [:show, :destroy]", "only: %i[destroy show]"));
    assert!(!check(&r).contains("asks for"));
}

#[test]
fn go_clients_are_no_routes() {
    let client = "package base\n\nfunc (c *Client) Labels() error {\n\treturn c.C.Get(c.Base()+\"/labels?scope=g\", &labels)\n}\n\n\
                  func (c *Client) Create(p *Project) error {\n\treturn c.C.Post(c.Base()+\"/projects\", p)\n}\n";
    let server = "package api\n\nfunc list(c *gin.Context) {}\n\nfunc Run() {\n\tr := gin.New()\n\tr.GET(\"/projects\", list)\n}\n";
    let r = Repo::with(&[("go.mod", "module shop\n"), ("base/client.go", client), ("api/api.go", server)]);
    let t = routes::routes(&r.load(), "", true);
    assert!(t.contains("GET /projects") && !t.contains("labels") && !t.contains("POST /projects"), "{t}");
}

type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);

fn all_say(cases: &[Case]) {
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
