//! Клиент REST API Трекера.
//!
//! Клиент ничего не знает про сеть напрямую: запросы идут через
//! [`HttpTransport`], поэтому в тестах вместо сети подставляется заглушка.

use ft_core::{
    Attachment, Board, BoardColumn, Comment, EntityRef, HistoryEntry, Issue, IssueKey, Link,
    LinkType, Queue, Transition, TransitionField, User,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::convert;
use crate::credentials::Credentials;
use crate::dto;
use crate::error::ApiError;
use crate::query::IssueQuery;
use crate::transport::{
    HttpRequest, HttpResponse, HttpTransport, Method, RequestClass, TransportError,
};

/// Размер страницы для списков: максимум, который отдаёт API.
const PAGE_SIZE: u32 = 100;

/// Сколько страниц справочника читаем максимум.
///
/// Защита от бесконечного цикла, если API перестанет уменьшать страницу:
/// 500 сотрудников или очередей для инструмента достаточно.
const MAX_REFERENCE_PAGES: u32 = 5;

/// Сколько страниц истории читаем максимум.
///
/// История бывает длинной, но бесконечной прокрутки в карточке нет: на
/// двух тысячах событий останавливаемся, чтобы не занять очередь запросов.
const MAX_HISTORY_PAGES: usize = 20;

/// Сколько символов ответа показывать в тексте ошибки.
const ERROR_BODY_LIMIT: usize = 300;

/// Значение `expand`, которое раскрывает обложку карточки в ссылки.
pub const EXPAND_DECORATION: &str = "sfDecoration";

/// Страница поиска: задачи и общее число совпадений, если Трекер его прислал.
///
/// `X-Total-Count` приходит не на всех ответах, поэтому число необязательное:
/// клиент не должен выдумывать «всего», если сервер его не сообщил.
#[derive(Clone, Debug)]
pub struct IssuePage {
    pub issues: Vec<Issue>,
    pub total: Option<usize>,
}

/// Портрет пользователя в Яндекс ID: оттуда берётся аватарка.
///
/// Публичный API Трекера адрес аватарки не отдаёт, а Passport отдаёт его
/// владельцу токена. Поэтому настоящая аватарка есть только у текущего
/// пользователя; остальным рисуются инициалы.
const PASSPORT_INFO_URL: &str = "https://login.yandex.ru/info?format=json";

/// Где лежат картинки аватарок Яндекс ID.
const AVATAR_BASE_URL: &str = "https://avatars.yandex.net/get-yapic";

#[derive(Debug)]
pub struct TrackerClient<T: HttpTransport> {
    transport: T,
    base_url: String,
    credentials: Credentials,
}

impl<T: HttpTransport> TrackerClient<T> {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.tracker.yandex.net/v3";

    pub fn new(transport: T, credentials: Credentials) -> Self {
        Self::with_base_url(transport, credentials, Self::DEFAULT_BASE_URL)
    }

    /// Клиент с другим адресом API — нужен тестам и локальным стендам.
    pub fn with_base_url(
        transport: T,
        credentials: Credentials,
        base_url: impl Into<String>,
    ) -> Self {
        Self {
            transport,
            base_url: base_url.into(),
            credentials,
        }
    }

    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// Текущий пользователь. Заодно проверяет, что токен и организация верные.
    pub fn myself(&self) -> Result<User, ApiError> {
        let dto: dto::UserDto = self.get("/myself", &[])?;
        Ok(convert::user(&dto))
    }

    /// Аватарка текущего пользователя из Яндекс ID.
    ///
    /// Публичный API Трекера её не отдаёт, поэтому идём в Passport тем же
    /// OAuth-токеном. У чужого пользователя так аватарку не получить: Passport
    /// отвечает только про владельца токена.
    pub fn my_avatar_url(&self) -> Result<Option<String>, ApiError> {
        let response = self.transport.execute(HttpRequest {
            method: Method::Get,
            url: PASSPORT_INFO_URL.to_owned(),
            headers: vec![
                (
                    "Authorization".to_owned(),
                    format!("OAuth {}", self.credentials.token.expose()),
                ),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            body: None,
            class: RequestClass::General,
        })?;
        let body = self.check_status(response)?;
        let info: PassportInfoDto = self.decode(&body)?;

        if info.is_avatar_empty {
            return Ok(None);
        }

        Ok(info
            .default_avatar_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .map(|id| format!("{AVATAR_BASE_URL}/{id}/islands-200")))
    }

    /// Доски организации. Колонки здесь пустые: их отдаёт [`Self::board_columns`].
    pub fn boards(&self) -> Result<Vec<Board>, ApiError> {
        let dtos: Vec<dto::BoardDto> = self.get("/boards", &page_query())?;
        Ok(dtos.into_iter().map(convert::board).collect())
    }

    /// Колонки доски вместе с привязанными к ним статусами.
    pub fn board_columns(&self, board_id: u64) -> Result<Vec<BoardColumn>, ApiError> {
        let dtos: Vec<dto::BoardColumnDto> =
            self.get(&format!("/boards/{board_id}/columns"), &[])?;
        Ok(dtos.into_iter().map(convert::board_column).collect())
    }

    /// Поиск задач на языке запросов Трекера.
    pub fn search(&self, query: &IssueQuery) -> Result<Vec<Issue>, ApiError> {
        Ok(self.search_page(query)?.issues)
    }

    /// Поиск с общим числом совпадений из `X-Total-Count`.
    pub fn search_page(&self, query: &IssueQuery) -> Result<IssuePage, ApiError> {
        let response = self.send_response(
            Method::Post,
            "/issues/_search",
            &query.to_query(),
            Some(query.to_body()),
            RequestClass::Search,
        )?;
        let total = response
            .header("X-Total-Count")
            .and_then(|value| value.trim().parse().ok());
        let dtos: Vec<dto::IssueDto> = self.decode(&response.body)?;
        Ok(IssuePage {
            issues: dtos
                .into_iter()
                .map(convert::issue)
                .collect::<Result<Vec<_>, _>>()?,
            total,
        })
    }

    pub fn issue(&self, key: &IssueKey) -> Result<Issue, ApiError> {
        // expand раскрывает обложку карточки в подписанные ссылки на картинку.
        let dto: dto::IssueDto = self.get(
            &format!("/issues/{key}"),
            &[("expand".to_owned(), EXPAND_DECORATION.to_owned())],
        )?;
        convert::issue(dto)
    }

    pub fn comments(&self, key: &IssueKey) -> Result<Vec<Comment>, ApiError> {
        let dtos: Vec<dto::CommentDto> =
            self.get(&format!("/issues/{key}/comments"), &page_query())?;
        Ok(dtos.into_iter().map(convert::comment).collect())
    }

    pub fn transitions(&self, key: &IssueKey) -> Result<Vec<Transition>, ApiError> {
        let dtos: Vec<dto::TransitionDto> = self.get(&format!("/issues/{key}/transitions"), &[])?;
        Ok(dtos.into_iter().map(convert::transition).collect())
    }

    /// Обязательные поля экрана перехода.
    ///
    /// Если у перехода нет экрана, список пуст. Экран может содержать и
    /// необязательные поля — они не нужны для выполнения перехода и в форму
    /// не попадают. Вид каждого обязательного поля уточняется отдельным
    /// запросом к `/fields/{key}`: там лежит тип значения и готовые варианты
    /// фиксированного списка.
    pub fn transition_fields(
        &self,
        transition: &Transition,
    ) -> Result<Vec<TransitionField>, ApiError> {
        let Some(screen_id) = transition.screen_id.as_deref() else {
            return Ok(Vec::new());
        };
        let screen: dto::ScreenDto = self.get(&format!("/screens/{screen_id}"), &[])?;
        let mut fields = Vec::new();
        for element in screen.elements.iter().filter(|element| element.required) {
            let Some(field) = element.field.as_ref() else {
                continue;
            };
            let key = field.key_or_id();
            if key.trim().is_empty() {
                continue;
            }
            let definition: dto::FieldDto = self.get(&format!("/fields/{key}"), &[])?;
            fields.push(convert::transition_field(
                &key,
                &field.display_name(),
                &definition,
            ));
        }
        Ok(fields)
    }

    /// Справочник приоритетов организации.
    pub fn priorities(&self) -> Result<Vec<EntityRef>, ApiError> {
        let dtos: Vec<dto::EntityDto> = self.get("/priorities", &page_query())?;
        Ok(dtos.iter().map(convert::entity).collect())
    }

    /// Справочник типов задач организации.
    ///
    /// Список общий для организации: какие из типов допустимы в конкретной
    /// очереди, API не сообщает — это выясняется отказом при сохранении.
    pub fn issue_types(&self) -> Result<Vec<EntityRef>, ApiError> {
        let dtos: Vec<dto::EntityDto> = self.get("/issuetypes", &page_query())?;
        Ok(dtos.iter().map(convert::entity).collect())
    }

    /// Сотрудники организации: из них выбирается исполнитель.
    ///
    /// Уволенные не попадают в список: у них остаётся аккаунт, но назначать
    /// им задачи бессмысленно. Признак — поле `dismissed` в ответе.
    ///
    /// Справочник читается страницами: в крупной организации сотрудников
    /// больше одной страницы, и человек со второй страницы иначе «не
    /// находился» бы при назначении.
    pub fn users(&self) -> Result<Vec<User>, ApiError> {
        let mut users = Vec::new();
        for page in 1..=MAX_REFERENCE_PAGES {
            let dtos: Vec<dto::UserDto> = self.get("/users", &page_query_at(page))?;
            let count = dtos.len();
            users.extend(
                dtos.iter()
                    .filter(|user| !user.dismissed)
                    .map(convert::user),
            );
            if count < PAGE_SIZE as usize {
                break;
            }
        }
        Ok(users)
    }

    /// Очереди организации: в них создаются задачи.
    ///
    /// Типы задач не запрашиваем: для справочника очередей достаточно ключа
    /// и названия. Доступные в очереди типы отдаёт [`Self::queues_with_types`].
    pub fn queues(&self) -> Result<Vec<EntityRef>, ApiError> {
        let mut queues = Vec::new();
        for page in 1..=MAX_REFERENCE_PAGES {
            let dtos: Vec<dto::EntityDto> = self.get("/queues", &page_query_at(page))?;
            let count = dtos.len();
            queues.extend(dtos.iter().map(convert::entity));
            if count < PAGE_SIZE as usize {
                break;
            }
        }
        Ok(queues)
    }

    /// Очереди вместе с типами задач, которые в них разрешены.
    ///
    /// `GET /queues` без `expand=types` типы не отдаёт, а общий справочник
    /// `/issuetypes` содержит типы всей организации. Поэтому фильтр для
    /// создания задачи берём здесь: `expand=types` добавляет в каждую очередь
    /// её `issueTypes`.
    pub fn queues_with_types(&self) -> Result<Vec<Queue>, ApiError> {
        let mut queues = Vec::new();
        for page in 1..=MAX_REFERENCE_PAGES {
            let mut query = page_query_at(page);
            query.push(("expand".to_owned(), "types".to_owned()));
            let dtos: Vec<dto::QueueDto> = self.get("/queues", &query)?;
            let count = dtos.len();
            queues.extend(dtos.iter().map(convert::queue));
            if count < PAGE_SIZE as usize {
                break;
            }
        }
        Ok(queues)
    }

    /// Справочник типов связей: ключ и названия с двух сторон.
    ///
    /// Метод не описан в официальной документации API, но отвечает так же,
    /// как `type` в связях задачи. Если Трекер его не отдаст, инструмент
    /// покажет известные типы из приложения.
    pub fn link_types(&self) -> Result<Vec<LinkType>, ApiError> {
        let dtos: Vec<dto::LinkTypeDto> = self.get("/linktypes", &[])?;
        Ok(dtos.into_iter().filter_map(convert::link_type).collect())
    }

    pub fn links(&self, key: &IssueKey) -> Result<Vec<Link>, ApiError> {
        let dtos: Vec<dto::LinkDto> = self.get(&format!("/issues/{key}/links"), &[])?;
        Ok(dtos.into_iter().filter_map(convert::link).collect())
    }

    /// Вложения задачи: и файлы, и картинки.
    ///
    /// Для картинок Трекер отдаёт ещё и адрес миниатюры — она в разы легче
    /// оригинала, поэтому в списках и карточках нужна именно она.
    pub fn attachments(&self, key: &IssueKey) -> Result<Vec<Attachment>, ApiError> {
        let dtos: Vec<dto::AttachmentDto> = self.get(&format!("/issues/{key}/attachments"), &[])?;
        Ok(dtos.into_iter().filter_map(convert::attachment).collect())
    }

    /// История изменений задачи: кто, когда и что изменил.
    ///
    /// Трекер отдаёт её постранично и в заголовке `Link` кладёт курсор
    /// следующей страницы (`id=…`). Читаем страницы подряд, пока сервер
    /// предлагает продолжение.
    pub fn changelog(&self, key: &IssueKey) -> Result<Vec<HistoryEntry>, ApiError> {
        let path = format!("/issues/{key}/changelog");
        let mut query = vec![
            ("perPage".to_owned(), PAGE_SIZE.to_string()),
            ("sort".to_owned(), "asc".to_owned()),
        ];
        let mut seen_ids = std::collections::HashSet::new();
        let mut entries = Vec::new();

        for _ in 0..MAX_HISTORY_PAGES {
            let response =
                self.send_response(Method::Get, &path, &query, None, RequestClass::General)?;
            let next_id = next_changelog_id(&response.headers);
            let dtos: Vec<dto::ChangelogEntryDto> = self.decode(&response.body)?;
            let count = dtos.len();
            entries.extend(dtos.into_iter().map(|dto| convert::history_entry(dto, key)));

            let Some(id) = next_id else {
                break;
            };
            // Защита от зацикленного курсора: повторный id не должен
            // заставлять вечно перечитывать одну и ту же страницу.
            if count == 0 || !seen_ids.insert(id.clone()) {
                break;
            }
            query = vec![
                ("perPage".to_owned(), PAGE_SIZE.to_string()),
                ("sort".to_owned(), "asc".to_owned()),
                ("id".to_owned(), id),
            ];
        }
        Ok(entries)
    }

    /// Скачивает картинку по публичному адресу без токена.
    ///
    /// Аватарки лежат на `avatars.yandex.net`; токен Трекера туда отправлять
    /// незачем, а подписанные адреса вложений и так работают без заголовков.
    pub fn download_public(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let response = self.transport.execute(HttpRequest {
            method: Method::Get,
            url: url.to_owned(),
            headers: vec![("Accept".to_owned(), "image/*".to_owned())],
            body: None,
            class: RequestClass::Media,
        })?;

        self.check_status(response)
    }

    /// Скачивает файл по адресу, который вернул Трекер.
    ///
    /// Адреса вложений и миниатюр абсолютные, поэтому метод принимает их
    /// целиком, а не путь внутри API.
    pub fn download(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let mut headers = self.auth_headers();
        for header in &mut headers {
            if header.0 == "Accept" {
                header.1 = "*/*".to_owned();
            }
        }

        let response = self.transport.execute(HttpRequest {
            method: Method::Get,
            url: url.to_owned(),
            headers,
            body: None,
            // Вложения и миниатюры лежат на S3: лимит API Трекера к ним не
            // относится, а общий класс ставил бы картинки в очередь запросов.
            class: RequestClass::Media,
        })?;

        self.check_status(response)
    }

    /// Заголовки, которые нужны любому запросу к Трекеру.
    fn auth_headers(&self) -> Vec<(String, String)> {
        vec![
            (
                "Authorization".to_owned(),
                format!("OAuth {}", self.credentials.token.expose()),
            ),
            (
                self.credentials.organization.header_name().to_owned(),
                self.credentials.organization.id.clone(),
            ),
            ("Accept".to_owned(), "application/json".to_owned()),
        ]
    }

    fn get<R: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<R, ApiError> {
        let body = self.send(Method::Get, path, query, None, RequestClass::General)?;
        self.decode(&body)
    }

    pub(crate) fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<Value>,
        class: RequestClass,
    ) -> Result<Vec<u8>, ApiError> {
        Ok(self.send_response(method, path, query, body, class)?.body)
    }

    /// Как [`Self::send`], но отдаёт и заголовки: из них берётся общее число
    /// совпадений для постраничных списков.
    fn send_response(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<Value>,
        class: RequestClass,
    ) -> Result<HttpResponse, ApiError> {
        let url = self.build_url(path, query)?;

        let mut headers = self.auth_headers();

        let body = match body {
            Some(value) => {
                headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
                Some(
                    serde_json::to_vec(&value).map_err(|source| ApiError::Decode {
                        source,
                        body: String::new(),
                    })?,
                )
            }
            None => None,
        };

        let response = self.transport.execute(HttpRequest {
            method,
            url,
            headers,
            body,
            class,
        })?;

        self.check_response(response)
    }

    /// Отправляет тело как есть: нужно для `multipart/form-data` при
    /// загрузке вложений, где JSON не подходит.
    pub(crate) fn send_raw(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        content_type: &str,
        body: Vec<u8>,
        class: RequestClass,
    ) -> Result<Vec<u8>, ApiError> {
        let url = self.build_url(path, query)?;

        let mut headers = self.auth_headers();
        headers.push(("Content-Type".to_owned(), content_type.to_owned()));

        let response = self.transport.execute(HttpRequest {
            method,
            url,
            headers,
            body: Some(body),
            class,
        })?;

        self.check_status(response)
    }

    fn check_status(&self, response: HttpResponse) -> Result<Vec<u8>, ApiError> {
        self.check_response(response).map(|response| response.body)
    }

    fn check_response(&self, response: HttpResponse) -> Result<HttpResponse, ApiError> {
        match response.status {
            200..=299 => Ok(response),
            401 => Err(ApiError::Unauthorized),
            403 => Err(ApiError::Forbidden(describe_error(&response.body))),
            404 => Err(ApiError::NotFound(describe_error(&response.body))),
            429 => Err(ApiError::RateLimited { retry_after: None }),
            status => Err(ApiError::Rejected {
                status,
                message: describe_error(&response.body),
            }),
        }
    }

    pub(crate) fn decode<R: DeserializeOwned>(&self, body: &[u8]) -> Result<R, ApiError> {
        serde_json::from_slice(body).map_err(|source| ApiError::Decode {
            source,
            body: truncate(&String::from_utf8_lossy(body)),
        })
    }

    fn build_url(&self, path: &str, query: &[(String, String)]) -> Result<String, ApiError> {
        let joined = format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let mut url = Url::parse(&joined)
            .map_err(|error| TransportError::BadUrl(format!("{joined}: {error}")))?;

        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(
                query
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str())),
            );
        }

        Ok(url.into())
    }
}

/// Ответ Passport о портрете текущего пользователя.
#[derive(Debug, Default, serde::Deserialize)]
struct PassportInfoDto {
    #[serde(default)]
    default_avatar_id: Option<String>,
    /// Портрет — заглушка, которую Яндекс выдаёт всем без своей фотографии.
    #[serde(default)]
    is_avatar_empty: bool,
}

fn page_query() -> Vec<(String, String)> {
    vec![("perPage".to_owned(), PAGE_SIZE.to_string())]
}

/// Страница справочника: номер нужен там, где список читается целиком.
fn page_query_at(page: u32) -> Vec<(String, String)> {
    vec![
        ("perPage".to_owned(), PAGE_SIZE.to_string()),
        ("page".to_owned(), page.to_string()),
    ]
}

/// Достаёт из тела ошибки человекочитаемый текст.
fn describe_error(body: &[u8]) -> String {
    serde_json::from_slice::<dto::ErrorDto>(body)
        .ok()
        .and_then(|dto| dto.describe())
        .unwrap_or_else(|| truncate(&String::from_utf8_lossy(body)))
}

fn truncate(text: &str) -> String {
    let mut result: String = text.chars().take(ERROR_BODY_LIMIT).collect();
    if text.chars().count() > ERROR_BODY_LIMIT {
        result.push('…');
    }
    result
}

/// Достаёт курсор следующей страницы истории из заголовка `Link`.
fn next_changelog_id(headers: &[(String, String)]) -> Option<String> {
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("Link") {
            continue;
        }
        for part in value.split(',') {
            let Some((target, parameters)) = part.split_once(';') else {
                continue;
            };
            let is_next = parameters.split(';').any(|parameter| {
                let parameter = parameter.trim();
                parameter
                    .strip_prefix("rel=")
                    .is_some_and(|relation| relation.trim().trim_matches('"') == "next")
            });
            if !is_next {
                continue;
            }
            let target = target.trim();
            let Some(target) = target
                .strip_prefix('<')
                .and_then(|target| target.strip_suffix('>'))
            else {
                continue;
            };
            let absolute = if target.contains("://") {
                target.to_owned()
            } else {
                format!(
                    "https://api.tracker.yandex.net/{}",
                    target.trim_start_matches('/')
                )
            };
            let Ok(url) = Url::parse(&absolute) else {
                continue;
            };
            if let Some((_, id)) = url.query_pairs().find(|(name, _)| name == "id") {
                return Some(id.into_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_long_error_body() {
        let long = "я".repeat(ERROR_BODY_LIMIT + 10);
        let result = truncate(&long);
        assert_eq!(result.chars().count(), ERROR_BODY_LIMIT + 1);
        assert!(result.ends_with('…'));
    }

    #[test]
    fn keeps_short_error_body_intact() {
        assert_eq!(truncate("коротко"), "коротко");
    }
}
