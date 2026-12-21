//! Окно обязательных полей перехода между статусами.
//!
//! Трекер сообщает их вместе с экраном перехода. Пока они не заполнены,
//! переход отклоняется с 422, поэтому окно показывает только обязательные
//! поля и не даёт отправить форму, пока все они пусты.

use eframe::egui::{self, RichText};

use ft_core::{TransitionField, TransitionFieldKind, User};

use crate::model::{MoveFieldDraft, MoveFieldValue, MoveForm};
use crate::theme::{regular, TEXT};
use crate::widgets::{is_service_account, notice};

/// Что пользователь сделал в форме.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveFormAction {
    Submit,
    Cancel,
}

/// Рисует модальное окно формы. Возвращает действие, если пользователь его
/// выбрал; применяет его модель.
pub fn show(ctx: &egui::Context, form: &mut MoveForm, users: &[User]) -> Option<MoveFormAction> {
    let mut action = None;

    let response = egui::Modal::new(egui::Id::unique("move_form_modal")).show(ctx, |ui| {
        ui.set_width(540.0);
        ui.label(
            RichText::new(format!("Переход в «{}»", form.target.display))
                .font(regular(16.0))
                .strong()
                .color(TEXT()),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("Для перехода нужно заполнить обязательные поля:")
                .font(regular(12.5))
                .color(crate::theme::MUTED()),
        );
        ui.add_space(12.0);

        for (index, draft) in form.fields.iter_mut().enumerate() {
            field(ui, index, draft, users, form.busy);
            ui.add_space(10.0);
        }

        if let Some(error) = &form.error {
            notice(ui, error, true);
            ui.add_space(8.0);
        }

        ui.separator();
        ui.horizontal(|ui| {
            let ready = form.is_complete() && !form.busy;
            if ui
                .add_enabled(ready, egui::Button::new("Перевести"))
                .clicked()
            {
                action = Some(MoveFormAction::Submit);
            }
            if ui
                .add_enabled(!form.busy, egui::Button::new("Отмена"))
                .clicked()
            {
                action = Some(MoveFormAction::Cancel);
            }
            if form.busy {
                ui.spinner();
                ui.label(RichText::new("Перевожу…").font(regular(11.5)));
            }
        });
    });

    if action.is_none() && !form.busy && response.should_close() {
        action = Some(MoveFormAction::Cancel);
    }

    action
}

fn field(ui: &mut egui::Ui, index: usize, draft: &mut MoveFieldDraft, users: &[User], busy: bool) {
    ui.label(
        RichText::new(&draft.field.label)
            .font(regular(12.5))
            .strong()
            .color(TEXT()),
    );
    ui.add_space(3.0);

    let mut toggle = None;
    {
        let MoveFieldDraft { field, value } = draft;
        ui.add_enabled_ui(!busy, |ui| match value {
            MoveFieldValue::Text(text) => {
                ui.add(
                    egui::TextEdit::singleline(text)
                        .desired_width(ui.available_width())
                        .hint_text("Введите значение"),
                );
            }
            MoveFieldValue::Choice(choice) => {
                choice_field(ui, index, field, choice);
            }
            MoveFieldValue::Users(selected) => {
                toggle = users_field(ui, index, field, selected, users);
            }
        });
    }

    if let Some(id) = toggle {
        draft.toggle_user(&id);
    }
}

/// Поле с фиксированным списком значений: например, выбор стенда.
fn choice_field(
    ui: &mut egui::Ui,
    index: usize,
    field: &TransitionField,
    choice: &mut Option<String>,
) {
    let TransitionFieldKind::Choice(options) = &field.kind else {
        return;
    };
    let current = choice
        .clone()
        .unwrap_or_else(|| "Выберите значение".to_owned());
    egui::ComboBox::from_id_salt(("move_form_choice", index, field.key.as_str()))
        .selected_text(RichText::new(current).font(regular(12.5)))
        .width(320.0)
        .show_ui(ui, |ui| {
            for option in options {
                let picked = choice.as_deref() == Some(option.as_str());
                if ui.selectable_label(picked, option).clicked() {
                    *choice = Some(option.clone());
                }
            }
        });
}

/// Поле-пользователь: одиночный выбор или несколько с удалением выбранных.
///
/// Возвращает идентификатор, который надо добавить или снять: саму запись в
/// черновике меняет модель (`MoveFieldDraft::toggle_user`).
fn users_field(
    ui: &mut egui::Ui,
    index: usize,
    field: &TransitionField,
    selected: &mut Vec<String>,
    users: &[User],
) -> Option<String> {
    let multiple = field.kind == TransitionFieldKind::Users;

    if selected.is_empty() {
        ui.label(
            RichText::new("Пользователь не выбран")
                .font(regular(11.5))
                .color(crate::theme::MUTED()),
        );
    } else {
        ui.horizontal_wrapped(|ui| {
            let mut remove = None;
            for id in selected.iter() {
                let name = users
                    .iter()
                    .find(|user| &user.id == id)
                    .map_or_else(|| id.clone(), |user| user.display.clone());
                if ui
                    .add(egui::Button::new(
                        RichText::new(format!("{name}  ×")).font(regular(12.0)),
                    ))
                    .on_hover_text("Убрать")
                    .clicked()
                {
                    remove = Some(id.clone());
                }
            }
            if let Some(id) = remove {
                selected.retain(|current| current != &id);
            }
        });
    }
    ui.add_space(3.0);

    let caption = if selected.is_empty() {
        "Выберите пользователя"
    } else if multiple {
        "Добавить пользователя"
    } else {
        "Изменить"
    };
    let mut picked = None;

    let mut combo = egui::ComboBox::from_id_salt(("move_form_user", index, field.key.as_str()))
        .selected_text(RichText::new(caption).font(regular(12.5)))
        .width(320.0);
    if multiple {
        // Для нескольких пользователей список не закрывается после первого
        // клика: иначе каждого следующего пришлось бы открывать заново.
        combo = combo.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    }
    combo.show_ui(ui, |ui| {
        let search_id = ui.make_persistent_id(("move_form_user_search", index, field.key.as_str()));
        let mut query = ui
            .data(|data| data.get_temp::<String>(search_id))
            .unwrap_or_default();
        ui.add(
            egui::TextEdit::singleline(&mut query)
                .desired_width(320.0)
                .hint_text("Поиск: имя или логин"),
        );
        ui.data_mut(|data| data.insert_temp(search_id, query.clone()));
        ui.separator();

        let needle = query.trim().to_lowercase();
        let mut shown = 0;
        for user in users.iter().filter(|user| !is_service_account(user)) {
            if !needle.is_empty()
                && !user.display.to_lowercase().contains(&needle)
                && !user
                    .login
                    .as_deref()
                    .is_some_and(|login| login.to_lowercase().contains(&needle))
            {
                continue;
            }
            shown += 1;
            let already = selected.contains(&user.id);
            if ui.selectable_label(already, &user.display).clicked() {
                picked = Some(user.id.clone());
            }
        }
        if shown == 0 {
            ui.label(
                RichText::new("Никого не нашли")
                    .font(regular(11.5))
                    .color(crate::theme::MUTED()),
            );
        }
    });

    picked
}
