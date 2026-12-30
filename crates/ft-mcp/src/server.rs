//! HTTP-сервер MCP внутри приложения.
//!
//! Протокол и транспорт берёт на себя `rmcp`: здесь остаётся собрать сервис,
//! ограничить доступ локальным адресом и токеном и дать приложению ручку
//! запуска и остановки.

use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler};

use crate::api::TrackerApi;
use crate::link::AppLink;
use crate::toolbox::{
    AddLinkArgs, AttachArgs, CallRecord, CommentArgs, CreateTaskArgs, DictionariesArgs, MoveArgs,
    ReferenceArgs, RemoveAttachmentArgs, RemoveLinkArgs, ReplaceAttachmentArgs, Shared, TaskArgs,
    TasksArgs, ToolOptions, ToolOutcome, Toolbox, UpdateTaskArgs,
};

/// Настройки запуска сервера.
#[derive(Clone, Debug)]
pub struct McpOptions {
    /// Порт на `127.0.0.1`.
    pub port: u16,
    /// Токен, без которого запросы не принимаются.
    pub token: String,
    /// Запретить правку задач.
    pub read_only: bool,
    /// Каталог для двоичных вложений.
    pub download_dir: PathBuf,
}

/// Почему сервер не поднялся.
#[derive(Debug)]
pub enum StartError {
    /// Порт занят или недоступен.
    Bind { port: u16, message: String },
    /// Не удалось запустить поток сервера.
    Thread(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bind { port, message } => {
                write!(f, "не удалось занять порт {port}: {message}")
            }
            Self::Thread(message) => write!(f, "не удалось запустить поток MCP: {message}"),
        }
    }
}

impl std::error::Error for StartError {}

/// Работающий сервер. Пока ручка жива, сервер слушает порт.
pub struct McpHandle {
    addr: SocketAddr,
    token: String,
    shared: Arc<Shared>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for McpHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpHandle")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl McpHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// Адрес, который нужно указать в конфигурации MCP-клиента.
    pub fn endpoint(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    /// Журнал вызовов, новые сверху.
    pub fn records(&self) -> Vec<CallRecord> {
        self.shared.records()
    }

    /// Сколько вызовов было с запуска сервера.
    pub fn call_count(&self) -> usize {
        self.shared.len()
    }

    /// Останавливает сервер и дожидается потока.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for McpHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Поднимает сервер на `127.0.0.1`.
pub fn start(link: Arc<dyn AppLink>, options: McpOptions) -> Result<McpHandle, StartError> {
    let listener =
        TcpListener::bind(("127.0.0.1", options.port)).map_err(|error| StartError::Bind {
            port: options.port,
            message: error.to_string(),
        })?;
    listener
        .set_nonblocking(true)
        .map_err(|error| StartError::Bind {
            port: options.port,
            message: error.to_string(),
        })?;
    let addr = listener.local_addr().map_err(|error| StartError::Bind {
        port: options.port,
        message: error.to_string(),
    })?;

    let shared = Arc::new(Shared::new());
    let api = Arc::new(TrackerApi::new(Arc::clone(&link)));
    let toolbox = Arc::new(Toolbox::new(
        Arc::clone(&link),
        api,
        ToolOptions {
            read_only: options.read_only,
            download_dir: options.download_dir.clone(),
        },
        Arc::clone(&shared),
    ));

    let service = StreamableHttpService::new(
        move || Ok(FtMcp::new(Arc::clone(&toolbox))),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true),
    );

    let guard = Guard {
        token: Arc::from(options.token.as_str()),
        hosts: vec![
            format!("127.0.0.1:{}", addr.port()),
            format!("localhost:{}", addr.port()),
        ],
    };

    let router = Router::new().route("/health", get(health)).merge(
        Router::new()
            .route_service("/mcp", service)
            .layer(middleware::from_fn_with_state(guard, guard_request)),
    );

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| StartError::Thread(error.to_string()))?;

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("ft-mcp".to_owned())
        .spawn(move || {
            let served = runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener)?;
                axum::serve(listener, router)
                    .with_graceful_shutdown(async {
                        let _ = shutdown_rx.await;
                    })
                    .await
            });
            let _ = served;
        })
        .map_err(|error| StartError::Thread(error.to_string()))?;

    Ok(McpHandle {
        addr,
        token: options.token,
        shared,
        shutdown: Some(shutdown_tx),
        thread: Some(thread),
    })
}

/// Проверка доступа: только свой хост, без браузерного Origin, с токеном.
#[derive(Clone)]
struct Guard {
    token: Arc<str>,
    hosts: Vec<String>,
}

/// Проверка живости: сервер слушает, токен не нужен.
///
/// По ней агент или скрипт отличает «приложение не запущено» (соединение
/// отклонено) от «токен не подошёл» (health отвечает, а `/mcp` — 401).
async fn health() -> Response {
    let body = serde_json::json!({
        "status": "ok",
        "service": "fasttracker-mcp",
        "version": crate::VERSION,
        "endpoint": "/mcp",
        "auth": "Bearer",
    });
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// Ошибка в формате JSON-RPC: клиент видит код, а не голый текст.
fn rpc_error(status: StatusCode, code: i64, message: &str) -> Response {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": { "code": code, "message": message },
    });
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

async fn guard_request(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return rpc_error(
            StatusCode::FORBIDDEN,
            -32002,
            "запросы из браузера запрещены",
        );
    }

    let host_ok = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .is_none_or(|host| guard.hosts.iter().any(|known| known == host));
    if !host_ok {
        return rpc_error(StatusCode::FORBIDDEN, -32002, "неизвестный хост");
    }

    let expected = format!("Bearer {}", guard.token);
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == expected);
    if !authorized {
        return rpc_error(
            StatusCode::UNAUTHORIZED,
            -32001,
            "нужен токен MCP: заголовок Authorization: Bearer <токен>",
        );
    }

    next.run(request).await
}

/// Инструменты в том виде, в каком их видит MCP-клиент.
#[derive(Clone)]
struct FtMcp {
    toolbox: Arc<Toolbox>,
}

impl FtMcp {
    fn new(toolbox: Arc<Toolbox>) -> Self {
        Self { toolbox }
    }

    /// Выполняет блокирующую работу вне потока рантайма.
    async fn run<F>(&self, body: F) -> Result<CallToolResult, ErrorData>
    where
        F: FnOnce(&Toolbox) -> Result<ToolOutcome, crate::toolbox::ToolError> + Send + 'static,
    {
        let toolbox = Arc::clone(&self.toolbox);
        match tokio::task::spawn_blocking(move || body(&toolbox)).await {
            Ok(Ok(outcome)) => Ok(to_result(outcome)),
            Ok(Err(error)) => Ok(CallToolResult::error(vec![ContentBlock::text(
                error.message,
            )])),
            Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "внутренняя ошибка MCP: {error}"
            ))])),
        }
    }
}

#[tool_router]
impl FtMcp {
    #[tool(
        name = "board",
        description = "Текущая доска FastTracker: название, колонки и их статусы. \
                       Начните с него, чтобы понять, в какую колонку можно перевести задачу.",
        annotations(read_only_hint = true)
    )]
    async fn board(&self) -> Result<CallToolResult, ErrorData> {
        self.run(|toolbox| toolbox.board()).await
    }

    #[tool(
        name = "me",
        description = "Кто работает под учётной записью приложения: имя, логин, почта \
                       и организация. Нужен, чтобы назначить задачу на себя: в assignee \
                       можно передать «@me».",
        annotations(read_only_hint = true)
    )]
    async fn me(&self) -> Result<CallToolResult, ErrorData> {
        self.run(|toolbox| toolbox.me()).await
    }

    #[tool(
        name = "dictionaries",
        description = "Справочники организации: сотрудники, приоритеты, типы задач, \
                       очереди и типы связей. Отсюда берутся допустимые значения для \
                       assignee, priority, issue_type, queue и relationship. \
                       kind сужает раздел, query фильтрует по названию, ключу или логину.",
        annotations(read_only_hint = true)
    )]
    async fn dictionaries(
        &self,
        Parameters(args): Parameters<DictionariesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.dictionaries(&args)).await
    }

    #[tool(
        name = "tasks",
        description = "Задачи текущей доски. Поддерживает серверный поиск по тексту \
                       (заголовок, описание, комментарии) и фильтр по колонке. \
                       Возвращает ключи, статусы, исполнителей и даты изменения.",
        annotations(read_only_hint = true)
    )]
    async fn tasks(
        &self,
        Parameters(args): Parameters<TasksArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.tasks(&args)).await
    }

    #[tool(
        name = "task",
        description = "Задача целиком: описание в разметке YFM, комментарии, вложения, связи \
                       и доступные переходы. Отсюда берутся ссылки для image и file \
                       и строка «Версия» для update_task.",
        annotations(read_only_hint = true)
    )]
    async fn task(
        &self,
        Parameters(args): Parameters<TaskArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.task(&args)).await
    }

    #[tool(
        name = "image",
        description = "Отдаёт картинку из задачи как изображение: скриншот из вложения или \
                       картинку из описания либо комментария. reference берётся из ответа task: \
                       ARCHGAN-142/inline-1 или ARCHGAN-142/att-1638.",
        annotations(read_only_hint = true)
    )]
    async fn image(
        &self,
        Parameters(args): Parameters<ReferenceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.image(&args)).await
    }

    #[tool(
        name = "file",
        description = "Отдаёт текстовый файл вложения или сохраняет двоичный в кеш и возвращает \
                       путь к нему. reference: ARCHGAN-142/att-1639 или ARCHGAN-142/file-1.",
        annotations(read_only_hint = true)
    )]
    async fn file(
        &self,
        Parameters(args): Parameters<ReferenceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.file(&args)).await
    }

    #[tool(
        name = "update_task",
        description = "Меняет любые поля задачи: заголовок, описание, исполнителя, приоритет, \
                       тип, срок и родителя. Исполнителя можно указать как «@me» — это \
                       текущий пользователь. Значения полей задаются ключом или названием \
                       («Критичный», «Ошибка», «Егор Смирнов»); исполнитель, срок и родитель \
                       снимаются пустой строкой, приоритет и тип — только задаются. \
                       if_updated — строка «Версия» из task: защита от чужой правки.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn update_task(
        &self,
        Parameters(args): Parameters<UpdateTaskArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.update_task(&args)).await
    }

    #[tool(
        name = "move",
        description = "Переводит задачу в колонку доски через доступный переход. Имя колонки — \
                       как в board. Если перехода нет, вернёт список доступных.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn move_task(
        &self,
        Parameters(args): Parameters<MoveArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.move_task(&args)).await
    }

    #[tool(
        name = "create_task",
        description = "Создаёт задачу в очереди, при необходимости подзадачу (parent — полный \
                       ключ). Можно сразу приложить файлы: они появятся во вложениях и \
                       ссылками в описании. Если какой-то файл не загрузится, задача всё \
                       равно создастся, а ответ перечислит неудачные файлы. Пути к файлам — \
                       абсолютные.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn create_task(
        &self,
        Parameters(args): Parameters<CreateTaskArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.create_task(&args)).await
    }

    #[tool(
        name = "add_link",
        description = "Ставит связь между задачами: relationship — тип из dictionaries \
                       (kind=\"link_types\"), например relates, depends on или «зависит от». \
                       target — полный ключ второй задачи.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn add_link(
        &self,
        Parameters(args): Parameters<AddLinkArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.add_link(&args)).await
    }

    #[tool(
        name = "remove_link",
        description = "Удаляет связь задачи: link — id связи из task («5» или «link-5») либо \
                       ключ второй задачи.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn remove_link(
        &self,
        Parameters(args): Parameters<RemoveLinkArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.remove_link(&args)).await
    }

    #[tool(
        name = "attach",
        description = "Загружает файлы в задачу и добавляет ссылки на них в описание или \
                       в уже существующий комментарий (comment_id из task). Удачные файлы \
                       прикладываются, неудачные перечисляются в ответе. Пути к файлам — \
                       абсолютные. Для нового комментария используйте comment.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn attach(
        &self,
        Parameters(args): Parameters<AttachArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.attach(&args)).await
    }

    #[tool(
        name = "remove_attachment",
        description = "Удаляет вложение из задачи и убирает ссылки на него из описания \
                       и комментариев. attachment — «att-1638» или номер из task.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn remove_attachment(
        &self,
        Parameters(args): Parameters<RemoveAttachmentArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.remove_attachment(&args))
            .await
    }

    #[tool(
        name = "replace_attachment",
        description = "Заменяет вложение новым файлом: загружает его, обновляет ссылки в \
                       описании и комментариях и удаляет старое. Старое останется, если \
                       ссылку не удалось обновить.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn replace_attachment(
        &self,
        Parameters(args): Parameters<ReplaceAttachmentArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.replace_attachment(&args))
            .await
    }

    #[tool(
        name = "comment",
        description = "Добавляет новый комментарий к задаче в разметке YFM. text можно не \
                       передавать, если есть files. Файлы загружаются по одному: удачные \
                       попадут в комментарий, неудачные будут перечислены в ответе. Пути к \
                       файлам — абсолютные. К уже существующему комментарию файлы добавляет \
                       attach.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn comment(
        &self,
        Parameters(args): Parameters<CommentArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run(move |toolbox| toolbox.comment(&args)).await
    }
}

#[tool_handler(
    name = "fasttracker",
    instructions = "Инструменты FastTracker дают доступ к задачам Яндекс Трекера из запущенного \
                    приложения: список задач текущей доски, карточка задачи с комментариями и \
                    вложениями, картинки и файлы, правка текста и любых полей, перевод по \
                    колонкам, комментарии, связи и вложения. Справочники (сотрудники, приоритеты, \
                    типы, очереди, типы связей) отдаёт dictionaries; кто вы — me (в assignee можно \
                    передать «@me»). Ключ задачи — вида ARCHGAN-142. Перед правкой прочитайте task."
)]
impl ServerHandler for FtMcp {}

fn to_result(outcome: ToolOutcome) -> CallToolResult {
    let mut content = vec![ContentBlock::text(outcome.text)];
    for image in outcome.images {
        content.push(ContentBlock::image(BASE64.encode(&image.data), image.mime));
    }
    CallToolResult::success(content)
}

/// Проверка, что сервер поднимается и отдаёт список инструментов без сети.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::testing::FakeLink;
    use crate::link::BoardView;
    use ft_core::{Board, BoardColumn, EntityRef};
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    fn link() -> Arc<FakeLink> {
        let link = FakeLink::new();
        *link.board.lock().expect("доска") = Some(BoardView {
            board: Board {
                id: 42,
                name: "Разработка".into(),
                columns: vec![BoardColumn {
                    id: "1".into(),
                    name: "Открыт".into(),
                    statuses: vec![EntityRef::new("1", "open", "Открыт")],
                }],
                use_ranking: false,
            },
            loaded: 1,
            has_more: false,
        });
        link
    }

    struct Response {
        status: u16,
        body: String,
    }

    fn exchange(addr: SocketAddr, request: String) -> Response {
        let mut stream = TcpStream::connect(addr).expect("соединение");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("таймаут");
        stream
            .write_all(request.as_bytes())
            .expect("запрос отправлен");

        let mut raw = String::new();
        stream.read_to_string(&mut raw).expect("ответ прочитан");
        let status = raw
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        Response { status, body: raw }
    }

    fn post(addr: SocketAddr, token: Option<&str>, origin: Option<&str>, body: &str) -> Response {
        let authorization = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let origin = origin
            .map(|origin| format!("Origin: {origin}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\n{authorization}{origin}\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        exchange(addr, request)
    }

    fn get(addr: SocketAddr, path: &str) -> Response {
        exchange(
            addr,
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
    }

    const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#;
    const LIST_TOOLS: &str = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;

    #[test]
    fn server_lists_tools_with_token() {
        let handle = start(
            link(),
            McpOptions {
                port: 0,
                token: "secret".into(),
                read_only: false,
                download_dir: std::env::temp_dir(),
            },
        )
        .expect("сервер поднялся");

        let initialized = post(handle.addr(), Some("secret"), None, INITIALIZE);
        assert_eq!(initialized.status, 200, "{}", initialized.body);
        let (_, payload) = initialized
            .body
            .split_once("\r\n\r\n")
            .expect("HTTP-ответ с телом");
        let info: serde_json::Value =
            serde_json::from_str(payload.trim()).expect("ответ initialize — JSON");
        assert_eq!(
            info["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION"),
            "версия MCP-сервера не должна отставать от версии пакета"
        );

        let listed = post(handle.addr(), Some("secret"), None, LIST_TOOLS);
        assert_eq!(listed.status, 200, "{}", listed.body);
        for tool in [
            "board",
            "tasks",
            "task",
            "image",
            "file",
            "me",
            "dictionaries",
            "create_task",
            "update_task",
            "move",
            "comment",
            "add_link",
            "remove_link",
            "attach",
            "remove_attachment",
            "replace_attachment",
        ] {
            assert!(
                listed.body.contains(&format!("\"name\":\"{tool}\"")),
                "в списке нет инструмента {tool}: {}",
                listed.body
            );
        }

        handle.stop();
    }

    #[test]
    fn requests_without_token_are_rejected() {
        let handle = start(
            link(),
            McpOptions {
                port: 0,
                token: "secret".into(),
                read_only: false,
                download_dir: std::env::temp_dir(),
            },
        )
        .expect("сервер поднялся");

        let response = post(handle.addr(), None, None, LIST_TOOLS);
        assert_eq!(response.status, 401);
        assert!(response.body.contains("\"jsonrpc\":\"2.0\""));
        assert!(response.body.contains("\"code\":-32001"));
        assert!(response.body.contains("Authorization: Bearer"));

        let response = post(handle.addr(), Some("other"), None, LIST_TOOLS);
        assert_eq!(response.status, 401);
        assert!(response.body.contains("\"code\":-32001"));

        handle.stop();
    }

    #[test]
    fn health_is_available_without_token() {
        let handle = start(
            link(),
            McpOptions {
                port: 0,
                token: "secret".into(),
                read_only: false,
                download_dir: std::env::temp_dir(),
            },
        )
        .expect("сервер поднялся");

        let response = get(handle.addr(), "/health");
        assert_eq!(response.status, 200, "{}", response.body);
        assert!(response.body.contains("\"status\":\"ok\""));
        assert!(response.body.contains("\"service\":\"fasttracker-mcp\""));
        assert!(!response.body.contains("secret"));

        handle.stop();
    }

    #[test]
    fn browser_origin_is_rejected() {
        let handle = start(
            link(),
            McpOptions {
                port: 0,
                token: "secret".into(),
                read_only: false,
                download_dir: std::env::temp_dir(),
            },
        )
        .expect("сервер поднялся");

        let response = post(
            handle.addr(),
            Some("secret"),
            Some("https://evil.test"),
            LIST_TOOLS,
        );
        assert_eq!(response.status, 403);
        assert!(response.body.contains("\"code\":-32002"));

        handle.stop();
    }

    #[test]
    fn stopped_server_frees_the_port() {
        let handle = start(
            link(),
            McpOptions {
                port: 0,
                token: "secret".into(),
                read_only: false,
                download_dir: std::env::temp_dir(),
            },
        )
        .expect("сервер поднялся");
        let port = handle.addr().port();
        handle.stop();

        // Порт снова свободен: сервер действительно остановился.
        let listener = TcpListener::bind(("127.0.0.1", port)).expect("порт освобождён");
        drop(listener);
    }
}
