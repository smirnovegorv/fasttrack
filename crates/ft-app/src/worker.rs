//! Фоновый поток: сеть и кеш картинок не должны останавливать интерфейс.
//!
//! Общение одностороннее: интерфейс отправляет команды, поток возвращает
//! события и просит перерисовать окно. Так UI-поток никогда не ждёт сеть.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use ft_api::{
    Credentials, IssuePatch, IssueQuery, Token, TrackerClient, TrackerWriter, UreqTransport,
    WriteAccess,
};
use ft_core::{Attachment, Board, Comment, Issue, IssueKey};
use ft_images::{CacheConfig, DecodedImage, FetchError, ImageCache, ImageFetcher};

use crate::config::SavedOrganization;

/// Поля задачи для доски: только то, что показывается на карточке.
const BOARD_FIELDS: [&str; 8] = [
    "key",
    "summary",
    "status",
    "assignee",
    "priority",
    "type",
    "boards",
    "sfDecoration",
];

/// Сколько задач запрашиваем за раз.
const PAGE_SIZE: u32 = 100;

#[derive(Debug)]
pub enum Command {
    /// Переключить организацию: пересоздать клиент и кеш картинок.
    SwitchOrganization(SavedOrganization),
    LoadBoards,
    LoadBoard {
        board_id: u64,
        name: String,
        query: String,
    },
    /// Открыть задачу: сначала основные поля, потом остальное.
    LoadIssue {
        key: IssueKey,
    },
    /// Сохранить заголовок задачи.
    SetSummary {
        key: IssueKey,
        summary: String,
    },
    LoadCover {
        key: String,
        url: String,
    },
}

#[derive(Debug)]
pub enum Event {
    Boards(Vec<Board>),
    Board {
        board: Board,
        issues: Vec<Issue>,
    },
    /// Задача открыта: показываем её сразу, не дожидаясь комментариев.
    IssueOpened(Box<Issue>),
    /// Подъехали комментарии и вложения.
    IssueExtras {
        key: IssueKey,
        comments: Vec<Comment>,
        attachments: Vec<Attachment>,
    },
    Cover {
        key: String,
        image: Arc<DecodedImage>,
    },
    Failed(String),
}

pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Worker")
    }
}

impl Worker {
    pub fn spawn(
        token: Token,
        write_queues: Vec<String>,
        cache_dir: PathBuf,
        ctx: egui::Context,
    ) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();

        std::thread::spawn(move || run(command_rx, event_tx, token, write_queues, cache_dir, ctx));

        Self {
            commands: command_tx,
            events: event_rx,
        }
    }

    pub fn send(&self, command: Command) {
        // Поток живёт столько же, сколько окно, поэтому ошибка отправки
        // означает лишь, что приложение закрывается.
        let _ = self.commands.send(command);
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

use eframe::egui;

/// Скачивание картинок через клиент Трекера.
#[derive(Debug)]
struct TrackerFetcher {
    client: Arc<TrackerClient<UreqTransport>>,
}

impl ImageFetcher for TrackerFetcher {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        self.client
            .download(url)
            .map_err(|error| FetchError::new(url, error.to_string()))
    }
}

fn run(
    commands: Receiver<Command>,
    events: Sender<Event>,
    token: Token,
    write_queues: Vec<String>,
    cache_dir: PathBuf,
    ctx: egui::Context,
) {
    let mut client: Option<Arc<TrackerClient<UreqTransport>>> = None;
    let mut cache: Option<ImageCache<TrackerFetcher>> = None;

    while let Ok(command) = commands.recv() {
        match command {
            Command::SwitchOrganization(organization) => {
                let credentials = Credentials::new(token.clone(), organization.organization());
                let new_client = Arc::new(TrackerClient::new(UreqTransport::new(), credentials));
                let fetcher = TrackerFetcher {
                    client: Arc::clone(&new_client),
                };
                cache = Some(ImageCache::new(
                    fetcher,
                    cache_dir.clone(),
                    CacheConfig::default(),
                ));
                client = Some(new_client);
            }

            Command::LoadBoards => {
                let Some(client) = &client else {
                    continue;
                };
                match client.boards() {
                    Ok(boards) => emit(&events, &ctx, Event::Boards(boards)),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::LoadBoard {
                board_id,
                name,
                query,
            } => {
                let Some(client) = &client else {
                    continue;
                };

                let result = (|| {
                    let columns = client.board_columns(board_id)?;
                    let issues = client.search(
                        &IssueQuery::new(query)
                            .per_page(PAGE_SIZE)
                            .fields(BOARD_FIELDS)
                            .expand(["sfDecoration"]),
                    )?;
                    Ok::<_, ft_api::ApiError>((columns, issues))
                })();

                match result {
                    Ok((columns, issues)) => {
                        let board = Board {
                            id: board_id,
                            name,
                            columns,
                            use_ranking: false,
                        };
                        // Запрос можно написать как угодно, но доска не должна
                        // показывать задачи, которых на ней нет.
                        let issues = board.keep_members(issues);
                        emit(&events, &ctx, Event::Board { board, issues });
                    }
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::LoadIssue { key } => {
                let Some(client) = &client else {
                    continue;
                };

                // Главное показываем сразу: один запрос вместо трёх
                // последовательных — это разница между третью секунды и
                // полутора.
                match client.issue(&key) {
                    Ok(issue) => emit(&events, &ctx, Event::IssueOpened(Box::new(issue))),
                    Err(error) => {
                        emit(&events, &ctx, Event::Failed(describe(&error)));
                        continue;
                    }
                }

                // Комментарии и вложения независимы, поэтому грузим их
                // одновременно.
                let (comments, attachments) = std::thread::scope(|scope| {
                    let comments = scope.spawn(|| client.comments(&key));
                    let attachments = scope.spawn(|| client.attachments(&key));
                    (
                        comments.join().unwrap_or_else(|_| Ok(Vec::new())),
                        attachments.join().unwrap_or_else(|_| Ok(Vec::new())),
                    )
                });

                emit(
                    &events,
                    &ctx,
                    Event::IssueExtras {
                        key,
                        comments: comments.unwrap_or_default(),
                        attachments: attachments.unwrap_or_default(),
                    },
                );
            }

            Command::SetSummary { key, summary } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::for_queues(&write_queues));
                match writer.update_issue(&key, &IssuePatch::new().summary(summary)) {
                    Ok(issue) => emit(&events, &ctx, Event::IssueOpened(Box::new(issue))),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::LoadCover { key, url } => {
                let Some(cache) = &cache else {
                    continue;
                };
                match cache.load_keyed(&key, &url) {
                    Ok(image) => emit(&events, &ctx, Event::Cover { key, image }),
                    Err(error) => {
                        // Картинка — украшение: без неё карточка показывается.
                        eprintln!("обложка {key}: {error}");
                    }
                }
            }
        }
    }
}

fn emit(events: &Sender<Event>, ctx: &egui::Context, event: Event) {
    if events.send(event).is_ok() {
        ctx.request_repaint();
    }
}

fn describe(error: &ft_api::ApiError) -> String {
    format!("{}. {}", error, error.user_hint())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_a_hint() {
        let message = describe(&ft_api::ApiError::Unauthorized);
        assert!(message.contains("Войдите"));
    }
}
