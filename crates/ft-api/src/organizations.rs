//! Найденная организация: идентификатор, название и вид.
//!
//! Яндекс 360 и Yandex Cloud отдают организации разными API, но для выбора
//! в интерфейсе они одинаковы. Вид нужен, чтобы знать, какой заголовок
//! отправлять в Трекер: `X-Org-ID` для 360 и `X-Cloud-Org-ID` для облака.

use crate::credentials::OrgKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundOrganization {
    pub id: String,
    pub title: String,
    pub kind: OrgKind,
}
