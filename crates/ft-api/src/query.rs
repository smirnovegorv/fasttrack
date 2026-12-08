//! Параметры поиска задач.
//!
//! Важная особенность Трекера: `perPage`, `page` и `fields` он принимает
//! только в строке запроса. Если положить их в тело `POST /issues/_search`,
//! они молча игнорируются — и вместо 30 КБ приходит 190 КБ со всеми полями.
//! Поэтому сборка запроса вынесена в отдельный тип с тестами.

use serde_json::{json, Value};

const SEARCH_PER_PAGE_DEFAULT: u32 = 50;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueQuery {
    text: Option<String>,
    per_page: Option<u32>,
    page: Option<u32>,
    fields: Vec<String>,
    expand: Vec<String>,
}

impl IssueQuery {
    /// Запрос на языке Трекера, например `Assignee: me() AND Resolution: empty()`.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// Запрос без условия — вернуть всё, что доступно.
    pub fn all() -> Self {
        Self::default()
    }

    pub fn per_page(mut self, per_page: u32) -> Self {
        self.per_page = Some(per_page.clamp(1, 100));
        self
    }

    pub fn page(mut self, page: u32) -> Self {
        self.page = Some(page.max(1));
        self
    }

    /// Проекция полей: заметно уменьшает ответ и ускоряет поиск.
    pub fn fields<I, S>(mut self, fields: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.fields = fields.into_iter().map(Into::into).collect();
        self
    }

    pub fn requested_fields(&self) -> &[String] {
        &self.fields
    }

    /// Дополнительные данные в ответе.
    ///
    /// `sfDecoration` разворачивает обложку карточки в подписанные ссылки на
    /// изображение; без него приходит только номер вложения.
    pub fn expand<I, S>(mut self, expand: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.expand = expand.into_iter().map(Into::into).collect();
        self
    }

    /// Параметры строки запроса.
    pub fn to_query(&self) -> Vec<(String, String)> {
        let mut query = Vec::new();
        query.push((
            "perPage".to_owned(),
            self.per_page.unwrap_or(SEARCH_PER_PAGE_DEFAULT).to_string(),
        ));
        if let Some(page) = self.page {
            query.push(("page".to_owned(), page.to_string()));
        }
        if !self.fields.is_empty() {
            query.push(("fields".to_owned(), self.fields.join(",")));
        }
        if !self.expand.is_empty() {
            query.push(("expand".to_owned(), self.expand.join(",")));
        }
        query
    }

    /// Тело `POST /issues/_search`: только сам запрос.
    pub fn to_body(&self) -> Value {
        match &self.text {
            Some(text) => json!({ "query": text }),
            None => json!({}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagination_and_projection_go_to_query_string() {
        let query = IssueQuery::new("Assignee: me()")
            .per_page(50)
            .page(2)
            .fields(["key", "summary"]);

        let pairs = query.to_query();
        assert!(pairs.contains(&("perPage".into(), "50".into())));
        assert!(pairs.contains(&("page".into(), "2".into())));
        assert!(pairs.contains(&("fields".into(), "key,summary".into())));
    }

    #[test]
    fn body_contains_only_the_query_text() {
        let query = IssueQuery::new("Assignee: me()").per_page(20).page(3);
        let body = query.to_body();

        assert_eq!(body, json!({ "query": "Assignee: me()" }));
        assert!(body.get("perPage").is_none(), "perPage в теле игнорируется");
        assert!(body.get("page").is_none(), "page в теле игнорируется");
    }

    #[test]
    fn default_page_size_is_sent_explicitly() {
        let pairs = IssueQuery::all().to_query();
        assert!(pairs.contains(&("perPage".into(), "50".into())));
    }

    #[test]
    fn page_size_is_clamped_to_api_limit() {
        assert!(IssueQuery::all()
            .per_page(1000)
            .to_query()
            .contains(&("perPage".into(), "100".into())));
        assert!(IssueQuery::all()
            .per_page(0)
            .to_query()
            .contains(&("perPage".into(), "1".into())));
    }

    #[test]
    fn page_number_starts_from_one() {
        // Нулевая страница не имеет смысла — подставляем первую.
        let pairs = IssueQuery::all().page(0).to_query();
        assert!(pairs.contains(&("page".into(), "1".into())));
    }

    #[test]
    fn query_without_text_has_empty_body() {
        assert_eq!(IssueQuery::all().to_body(), json!({}));
    }

    #[test]
    fn expand_goes_to_query_string() {
        let pairs = IssueQuery::all().expand(["sfDecoration"]).to_query();
        assert!(pairs.contains(&("expand".into(), "sfDecoration".into())));
    }

    #[test]
    fn expand_is_absent_by_default() {
        let pairs = IssueQuery::all().to_query();
        assert!(!pairs.iter().any(|(key, _)| key == "expand"));
    }

    #[test]
    fn fields_are_comma_separated() {
        let pairs = IssueQuery::all()
            .fields(["key", "status", "assignee"])
            .to_query();
        let fields = pairs
            .iter()
            .find(|(key, _)| key == "fields")
            .map(|(_, value)| value.as_str());
        assert_eq!(fields, Some("key,status,assignee"));
    }
}
