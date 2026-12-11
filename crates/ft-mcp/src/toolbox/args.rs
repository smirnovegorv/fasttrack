use schemars::JsonSchema;
use serde::Deserialize;

/// Параметры инструмента `tasks`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct TasksArgs {
    /// Колонка доски: имя или id. Без неё — все задачи.
    pub column: Option<String>,
    /// Текст для поиска по заголовку, описанию и комментариям.
    pub query: Option<String>,
    /// Сколько задач вернуть: от 1 до 100, по умолчанию 50.
    pub limit: Option<u32>,
    /// Номер страницы, начиная с 1.
    pub page: Option<u32>,
}

/// Параметры инструментов, которым нужна одна задача.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct TaskArgs {
    /// Ключ задачи, например ARCHGAN-142.
    pub key: String,
}

/// Ссылка на вложение или картинку из текста задачи.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ReferenceArgs {
    /// Ссылка вида ARCHGAN-142/att-1638, ARCHGAN-142/inline-1 или ARCHGAN-142/file-1.
    pub reference: String,
}

/// Параметры инструмента `update_task`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct UpdateTaskArgs {
    /// Ключ задачи.
    pub key: String,
    /// Новый заголовок. Не передавайте, если заголовок менять не нужно.
    pub summary: Option<String>,
    /// Новое описание целиком, в разметке YFM. Пустая строка очищает описание.
    pub description: Option<String>,
    /// Исполнитель: логин или отображаемое имя, например «Егор Смирнов».
    /// Пустая строка снимает исполнителя.
    pub assignee: Option<String>,
    /// Приоритет: ключ или название, например «Критичный».
    /// Снять приоритет нельзя: API такого не умеет.
    pub priority: Option<String>,
    /// Тип задачи: ключ или название, например «Ошибка».
    /// Снять тип нельзя: API такого не умеет.
    pub issue_type: Option<String>,
    /// Срок в формате ГГГГ-ММ-ДД. Пустая строка снимает срок.
    pub deadline: Option<String>,
    /// Родительская задача: полный ключ, например ARCHGAN-5.
    /// Пустая строка снимает родителя.
    pub parent: Option<String>,
    /// Значение строки «Версия» из task: защита от затирания чужой правки.
    pub if_updated: Option<String>,
}

/// Параметры инструмента `move`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct MoveArgs {
    /// Ключ задачи.
    pub key: String,
    /// Колонка, в которую нужно перевести: имя или id с доски.
    pub column: String,
}

/// Параметры инструмента `comment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct CommentArgs {
    /// Ключ задачи.
    pub key: String,
    /// Текст комментария в разметке YFM. Можно не передавать, если есть файлы.
    pub text: Option<String>,
    /// Абсолютные пути к файлам, которые нужно приложить к комментарию.
    /// Каждый файл загружается в задачу, а в текст добавляется ссылка.
    pub files: Option<Vec<String>>,
}

/// Параметры инструмента `create_task`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct CreateTaskArgs {
    /// Очередь, например ARCHGAN.
    pub queue: String,
    /// Заголовок задачи.
    pub summary: String,
    /// Описание в разметке YFM. Файлы добавляются ссылками в конец.
    pub description: Option<String>,
    /// Абсолютные пути к файлам: они появятся во вложениях и в описании.
    pub files: Option<Vec<String>>,
    /// Исполнитель: логин или отображаемое имя.
    pub assignee: Option<String>,
    /// Приоритет: ключ или название.
    pub priority: Option<String>,
    /// Тип задачи: ключ или название.
    pub issue_type: Option<String>,
    /// Срок в формате ГГГГ-ММ-ДД.
    pub deadline: Option<String>,
    /// Родительская задача: полный ключ, например ARCHGAN-5.
    pub parent: Option<String>,
}

/// Параметры инструмента `dictionaries`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct DictionariesArgs {
    /// Что показать: users, priorities, issue_types, queues, link_types
    /// или all. По умолчанию all.
    pub kind: Option<String>,
    /// Фильтр по названию, ключу или логину.
    pub query: Option<String>,
    /// Сколько строк показать в каждом разделе: от 1 до 200, по умолчанию 50.
    pub limit: Option<u32>,
}

/// Параметры инструмента `add_link`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddLinkArgs {
    /// Ключ задачи, от которой ставится связь.
    pub key: String,
    /// Тип связи: ключ или название из dictionaries (kind="link_types"),
    /// например relates, depends on или «зависит от».
    pub relationship: String,
    /// Ключ второй задачи, например ARCHGAN-7.
    pub target: String,
}

/// Параметры инструмента `remove_link`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RemoveLinkArgs {
    /// Ключ задачи.
    pub key: String,
    /// Связь: её id из task («5» или «link-5») либо ключ второй задачи.
    pub link: String,
}

/// Параметры инструмента `attach`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AttachArgs {
    /// Ключ задачи.
    pub key: String,
    /// Абсолютные пути к файлам.
    pub files: Vec<String>,
    /// Комментарий, к которому добавить ссылки: id из task (например, 1791).
    /// Без него ссылки добавляются в описание задачи.
    pub comment_id: Option<String>,
}

/// Параметры инструмента `remove_attachment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RemoveAttachmentArgs {
    /// Ключ задачи.
    pub key: String,
    /// Вложение: «att-1638» или номер «1638» из ответа task.
    pub attachment: String,
}

/// Параметры инструмента `replace_attachment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ReplaceAttachmentArgs {
    /// Ключ задачи.
    pub key: String,
    /// Старое вложение: «att-1638» или номер.
    pub attachment: String,
    /// Абсолютный путь к новому файлу.
    pub file: String,
}
