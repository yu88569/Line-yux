use crate::protocol::ChatInfo;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const MAX_CATEGORY_NAME_CHARS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChatKind {
    Friend,
    Group,
    OfficialAccount,
    OpenChat,
}

impl ChatKind {
    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::Friend => "cat_kind_friend",
            Self::Group => "cat_kind_group",
            Self::OfficialAccount => "cat_kind_official_account",
            Self::OpenChat => "cat_kind_openchat",
        }
    }
}

pub fn classify_chat(chat: &ChatInfo) -> ChatKind {
    if chat.kind.eq_ignore_ascii_case("openchat")
        || chat.kind.eq_ignore_ascii_case("square")
        || chat.mid.starts_with('m')
    {
        return ChatKind::OpenChat;
    }
    if chat.kind.eq_ignore_ascii_case("bot")
        || chat.kind.eq_ignore_ascii_case("oa")
        || chat.kind.eq_ignore_ascii_case("official")
        || chat.kind.eq_ignore_ascii_case("official_account")
        || chat.mid.starts_with('b')
    {
        return ChatKind::OfficialAccount;
    }
    if chat.kind.eq_ignore_ascii_case("group")
        || chat.kind.eq_ignore_ascii_case("room")
        || chat.mid.starts_with(['c', 'r'])
    {
        return ChatKind::Group;
    }
    ChatKind::Friend
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltInCategory {
    All,
    Friends,
    Groups,
    OfficialAccounts,
    OpenChat,
}

impl BuiltInCategory {
    pub const ALL: [BuiltInCategory; 5] = [
        Self::All,
        Self::Friends,
        Self::Groups,
        Self::OfficialAccounts,
        Self::OpenChat,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Friends => "friends",
            Self::Groups => "groups",
            Self::OfficialAccounts => "official_accounts",
            Self::OpenChat => "openchat",
        }
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::All => "cat_all",
            Self::Friends => "cat_friends",
            Self::Groups => "cat_groups",
            Self::OfficialAccounts => "cat_official_accounts",
            Self::OpenChat => "cat_openchat",
        }
    }

    pub fn label(self) -> String {
        crate::i18n::t(self.i18n_key())
    }

    pub fn is_always_visible(self) -> bool {
        matches!(self, Self::All)
    }

    pub fn matches(self, chat: &ChatInfo) -> bool {
        match self {
            Self::All => true,
            Self::Friends => classify_chat(chat) == ChatKind::Friend,
            Self::Groups => classify_chat(chat) == ChatKind::Group,
            Self::OfficialAccounts => classify_chat(chat) == ChatKind::OfficialAccount,
            Self::OpenChat => classify_chat(chat) == ChatKind::OpenChat,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatCategoryKind {
    BuiltIn {
        builtin: BuiltInCategory,
    },
    Custom {
        name: String,
        #[serde(default)]
        chat_mids: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCategory {
    pub id: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(flatten)]
    pub kind: ChatCategoryKind,
}

impl ChatCategory {
    pub fn builtin(builtin: BuiltInCategory) -> Self {
        Self {
            id: builtin.id().to_string(),
            visible: true,
            kind: ChatCategoryKind::BuiltIn { builtin },
        }
    }

    pub fn display_name(&self) -> String {
        match &self.kind {
            ChatCategoryKind::BuiltIn { builtin } => builtin.label(),
            ChatCategoryKind::Custom { name, .. } => name.clone(),
        }
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self.kind, ChatCategoryKind::BuiltIn { .. })
    }

    pub fn is_all(&self) -> bool {
        matches!(
            self.kind,
            ChatCategoryKind::BuiltIn {
                builtin: BuiltInCategory::All
            }
        )
    }

    pub fn custom_mids(&self) -> Option<&[String]> {
        match &self.kind {
            ChatCategoryKind::Custom { chat_mids, .. } => Some(chat_mids.as_slice()),
            ChatCategoryKind::BuiltIn { .. } => None,
        }
    }

    pub fn matches(&self, chat: &ChatInfo) -> bool {
        match &self.kind {
            ChatCategoryKind::BuiltIn { builtin } => builtin.matches(chat),
            ChatCategoryKind::Custom { chat_mids, .. } => {
                chat_mids.iter().any(|mid| mid == &chat.mid)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryError {
    EmptyName,
    NameTooLong,
    DuplicateName,
    NotFound,
    BuiltInImmutable,
    AllAlwaysVisible,
}

impl CategoryError {
    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::EmptyName => "cat_err_empty_name",
            Self::NameTooLong => "cat_err_name_too_long",
            Self::DuplicateName => "cat_err_duplicate_name",
            Self::NotFound => "cat_err_not_found",
            Self::BuiltInImmutable => "cat_err_builtin_immutable",
            Self::AllAlwaysVisible => "cat_err_all_visible",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatCategoriesConfig {
    pub categories: Vec<ChatCategory>,
    pub active_category_id: String,
}

impl Default for ChatCategoriesConfig {
    fn default() -> Self {
        Self {
            categories: BuiltInCategory::ALL
                .into_iter()
                .map(ChatCategory::builtin)
                .collect(),
            active_category_id: BuiltInCategory::All.id().to_string(),
        }
    }
}

fn is_builtin_id(id: &str) -> bool {
    BuiltInCategory::ALL.iter().any(|b| b.id() == id)
}

fn normalize_mids(mids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in mids {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn next_custom_id(used_ids: &HashSet<String>) -> String {
    let mut n: u64 = 1;
    loop {
        let candidate = format!("custom-{n}");
        if !used_ids.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

impl ChatCategoriesConfig {
    pub fn normalize(&mut self) {
        let mut seen_builtins = HashSet::new();
        let mut used_ids: HashSet<String> = BuiltInCategory::ALL
            .iter()
            .map(|b| b.id().to_string())
            .collect();
        let mut normalized = Vec::with_capacity(self.categories.len().max(5));

        for cat in self.categories.drain(..) {
            match cat.kind {
                ChatCategoryKind::BuiltIn { builtin } => {
                    if seen_builtins.insert(builtin) {
                        normalized.push(ChatCategory {
                            id: builtin.id().to_string(),
                            visible: if builtin.is_always_visible() {
                                true
                            } else {
                                cat.visible
                            },
                            kind: ChatCategoryKind::BuiltIn { builtin },
                        });
                    }
                }
                ChatCategoryKind::Custom { name, chat_mids } => {
                    let trimmed = name.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let clamped_name: String =
                        trimmed.chars().take(MAX_CATEGORY_NAME_CHARS).collect();
                    let raw_id = cat.id.trim();
                    let id = if raw_id.is_empty()
                        || is_builtin_id(raw_id)
                        || used_ids.contains(raw_id)
                    {
                        next_custom_id(&used_ids)
                    } else {
                        raw_id.to_string()
                    };
                    used_ids.insert(id.clone());
                    normalized.push(ChatCategory {
                        id,
                        visible: cat.visible,
                        kind: ChatCategoryKind::Custom {
                            name: clamped_name,
                            chat_mids: normalize_mids(chat_mids),
                        },
                    });
                }
            }
        }

        for builtin in BuiltInCategory::ALL {
            if seen_builtins.insert(builtin) {
                normalized.push(ChatCategory::builtin(builtin));
            }
        }

        if let Some(pos) = normalized.iter().position(ChatCategory::is_all) {
            let mut all = normalized.remove(pos);
            all.visible = true;
            normalized.insert(0, all);
        }

        self.categories = normalized;

        let active_valid = self
            .categories
            .iter()
            .any(|c| c.visible && c.id == self.active_category_id);
        if !active_valid {
            self.active_category_id = BuiltInCategory::All.id().to_string();
        }
    }

    pub fn active_category(&self) -> &ChatCategory {
        self.categories
            .iter()
            .find(|c| c.visible && c.id == self.active_category_id)
            .or_else(|| self.categories.iter().find(|c| c.is_all()))
            .unwrap_or(&self.categories[0])
    }

    pub fn find(&self, id: &str) -> Option<&ChatCategory> {
        self.categories.iter().find(|c| c.id == id)
    }

    pub fn visible_categories(&self) -> impl Iterator<Item = &ChatCategory> {
        self.categories.iter().filter(|c| c.visible)
    }

    pub fn custom_categories(&self) -> impl Iterator<Item = &ChatCategory> {
        self.categories.iter().filter(|c| !c.is_builtin())
    }

    pub fn matches_active(&self, chat: &ChatInfo) -> bool {
        self.active_category().matches(chat)
    }

    pub fn chat_in_custom(&self, category_id: &str, chat_mid: &str) -> bool {
        self.find(category_id)
            .and_then(ChatCategory::custom_mids)
            .is_some_and(|mids| mids.iter().any(|m| m == chat_mid))
    }

    pub fn unread_count(
        &self,
        category: &ChatCategory,
        chats: &[ChatInfo],
        is_hidden: impl Fn(&str) -> bool,
    ) -> i64 {
        chats
            .iter()
            .filter(|c| !is_hidden(&c.mid) && category.matches(c) && c.unread > 0)
            .fold(0i64, |acc, c| acc.saturating_add(c.unread))
    }

    pub fn chat_count(
        &self,
        category: &ChatCategory,
        chats: &[ChatInfo],
        is_hidden: impl Fn(&str) -> bool,
    ) -> usize {
        chats
            .iter()
            .filter(|c| !is_hidden(&c.mid) && category.matches(c))
            .count()
    }

    pub fn set_active(&mut self, id: &str) -> bool {
        if self.categories.iter().any(|c| c.visible && c.id == id) {
            self.active_category_id = id.to_string();
            true
        } else {
            false
        }
    }

    fn validate_name(&self, name: &str, exclude_id: Option<&str>) -> Result<String, CategoryError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(CategoryError::EmptyName);
        }
        if trimmed.chars().count() > MAX_CATEGORY_NAME_CHARS {
            return Err(CategoryError::NameTooLong);
        }
        let needle = trimmed.to_lowercase();
        let duplicate = self.categories.iter().any(|cat| {
            if exclude_id.is_some_and(|ex| ex == cat.id) {
                return false;
            }
            cat.display_name().trim().to_lowercase() == needle
        });
        if duplicate {
            return Err(CategoryError::DuplicateName);
        }
        Ok(trimmed.to_string())
    }

    pub fn create_custom(
        &mut self,
        name: &str,
        chat_mids: Vec<String>,
    ) -> Result<String, CategoryError> {
        let valid_name = self.validate_name(name, None)?;
        let used_ids: HashSet<String> = self.categories.iter().map(|c| c.id.clone()).collect();
        let id = next_custom_id(&used_ids);
        self.categories.push(ChatCategory {
            id: id.clone(),
            visible: true,
            kind: ChatCategoryKind::Custom {
                name: valid_name,
                chat_mids: normalize_mids(chat_mids),
            },
        });
        Ok(id)
    }

    pub fn update_custom(
        &mut self,
        id: &str,
        new_name: &str,
        chat_mids: Vec<String>,
    ) -> Result<(), CategoryError> {
        let Some(pos) = self.categories.iter().position(|c| c.id == id) else {
            return Err(CategoryError::NotFound);
        };
        if self.categories[pos].is_builtin() {
            return Err(CategoryError::BuiltInImmutable);
        }
        let valid_name = self.validate_name(new_name, Some(id))?;
        if let ChatCategoryKind::Custom {
            name,
            chat_mids: existing,
        } = &mut self.categories[pos].kind
        {
            *name = valid_name;
            *existing = normalize_mids(chat_mids);
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn rename_custom(&mut self, id: &str, new_name: &str) -> Result<(), CategoryError> {
        let existing_mids = match self.find(id) {
            None => return Err(CategoryError::NotFound),
            Some(cat) if cat.is_builtin() => return Err(CategoryError::BuiltInImmutable),
            Some(cat) => cat.custom_mids().unwrap_or(&[]).to_vec(),
        };
        self.update_custom(id, new_name, existing_mids)
    }

    #[allow(dead_code)]
    pub fn set_custom_members(
        &mut self,
        id: &str,
        chat_mids: Vec<String>,
    ) -> Result<(), CategoryError> {
        let Some(cat) = self.categories.iter_mut().find(|c| c.id == id) else {
            return Err(CategoryError::NotFound);
        };
        match &mut cat.kind {
            ChatCategoryKind::BuiltIn { .. } => Err(CategoryError::BuiltInImmutable),
            ChatCategoryKind::Custom {
                chat_mids: target, ..
            } => {
                *target = normalize_mids(chat_mids);
                Ok(())
            }
        }
    }

    pub fn toggle_chat_in_custom(
        &mut self,
        category_id: &str,
        chat_mid: &str,
    ) -> Result<bool, CategoryError> {
        let mid = chat_mid.trim();
        let Some(cat) = self.categories.iter_mut().find(|c| c.id == category_id) else {
            return Err(CategoryError::NotFound);
        };
        match &mut cat.kind {
            ChatCategoryKind::BuiltIn { .. } => Err(CategoryError::BuiltInImmutable),
            ChatCategoryKind::Custom { chat_mids, .. } => {
                if let Some(pos) = chat_mids.iter().position(|m| m == mid) {
                    chat_mids.remove(pos);
                    Ok(false)
                } else {
                    if !mid.is_empty() {
                        chat_mids.push(mid.to_string());
                    }
                    Ok(true)
                }
            }
        }
    }

    pub fn set_visible(&mut self, id: &str, visible: bool) -> Result<(), CategoryError> {
        let Some(cat) = self.categories.iter_mut().find(|c| c.id == id) else {
            return Err(CategoryError::NotFound);
        };
        if cat.is_all() && !visible {
            return Err(CategoryError::AllAlwaysVisible);
        }
        cat.visible = visible;
        if !visible && self.active_category_id == id {
            self.active_category_id = BuiltInCategory::All.id().to_string();
        }
        Ok(())
    }

    pub fn move_category(&mut self, id: &str, direction: MoveDirection) -> bool {
        let Some(pos) = self.categories.iter().position(|c| c.id == id) else {
            return false;
        };
        if pos == 0 {
            return false;
        }
        match direction {
            MoveDirection::Up => {
                if pos <= 1 {
                    return false;
                }
                self.categories.swap(pos, pos - 1);
                true
            }
            MoveDirection::Down => {
                if pos + 1 >= self.categories.len() {
                    return false;
                }
                self.categories.swap(pos, pos + 1);
                true
            }
        }
    }

    pub fn delete_custom(&mut self, id: &str) -> Result<(), CategoryError> {
        let Some(pos) = self.categories.iter().position(|c| c.id == id) else {
            return Err(CategoryError::NotFound);
        };
        if self.categories[pos].is_builtin() {
            return Err(CategoryError::BuiltInImmutable);
        }
        self.categories.remove(pos);
        if self.active_category_id == id {
            self.active_category_id = BuiltInCategory::All.id().to_string();
        }
        Ok(())
    }

    pub fn reset_defaults(&mut self) {
        let customs: Vec<ChatCategory> = self
            .categories
            .drain(..)
            .filter(|c| !c.is_builtin())
            .collect();
        let mut rebuilt: Vec<ChatCategory> = BuiltInCategory::ALL
            .into_iter()
            .map(ChatCategory::builtin)
            .collect();
        rebuilt.extend(customs);
        self.categories = rebuilt;
        self.normalize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_chat(mid: &str, kind: &str, unread: i64) -> ChatInfo {
        ChatInfo {
            mid: mid.into(),
            name: mid.into(),
            kind: kind.into(),
            avatar_path: None,
            last_activity: 0,
            unread,
            preview: String::new(),
            muted: false,
        }
    }

    #[test]
    fn default_has_five_builtins_in_expected_order() {
        let cfg = ChatCategoriesConfig::default();
        let ids: Vec<&str> = cfg.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            ["all", "friends", "groups", "official_accounts", "openchat"]
        );
        assert!(cfg.categories.iter().all(|c| c.visible));
        assert_eq!(cfg.active_category_id, "all");
        assert!(cfg.active_category().is_all());
    }

    #[test]
    fn classifies_all_four_chat_kinds_accurately() {
        assert_eq!(classify_chat(&make_chat("u123", "dm", 0)), ChatKind::Friend);
        assert_eq!(classify_chat(&make_chat("u123", "", 0)), ChatKind::Friend);
        assert_eq!(
            classify_chat(&make_chat("c123", "group", 0)),
            ChatKind::Group
        );
        assert_eq!(classify_chat(&make_chat("r123", "", 0)), ChatKind::Group);
        assert_eq!(
            classify_chat(&make_chat("u123", "room", 0)),
            ChatKind::Group
        );
        assert_eq!(
            classify_chat(&make_chat("u999", "bot", 0)),
            ChatKind::OfficialAccount
        );
        assert_eq!(
            classify_chat(&make_chat("u999", "OA", 0)),
            ChatKind::OfficialAccount
        );
        assert_eq!(
            classify_chat(&make_chat("b999", "", 0)),
            ChatKind::OfficialAccount
        );
        assert_eq!(classify_chat(&make_chat("m123", "", 0)), ChatKind::OpenChat);
        assert_eq!(
            classify_chat(&make_chat("u123", "openchat", 0)),
            ChatKind::OpenChat
        );
        assert_eq!(
            classify_chat(&make_chat("u123", "square", 0)),
            ChatKind::OpenChat
        );

        let friend = make_chat("u1", "dm", 0);
        let group = make_chat("c1", "group", 0);
        let oa = make_chat("u2", "bot", 0);
        let open = make_chat("m1", "openchat", 0);
        for c in [&friend, &group, &oa, &open] {
            assert!(BuiltInCategory::All.matches(c));
        }
        assert!(BuiltInCategory::Friends.matches(&friend));
        assert!(!BuiltInCategory::Friends.matches(&oa));
        assert!(BuiltInCategory::Groups.matches(&group));
        assert!(BuiltInCategory::OfficialAccounts.matches(&oa));
        assert!(BuiltInCategory::OpenChat.matches(&open));
    }

    #[test]
    fn custom_crud_validation_and_membership_toggle() {
        let mut cfg = ChatCategoriesConfig::default();

        assert_eq!(
            cfg.create_custom("   ", vec![]),
            Err(CategoryError::EmptyName)
        );
        assert_eq!(
            cfg.create_custom(&"ก".repeat(MAX_CATEGORY_NAME_CHARS + 1), vec![]),
            Err(CategoryError::NameTooLong)
        );

        let work_id = cfg
            .create_custom(
                " งาน ",
                vec!["u1".into(), "c1".into(), "u1".into(), " ".into()],
            )
            .unwrap();
        assert_eq!(work_id, "custom-1");
        assert_eq!(
            cfg.find(&work_id).unwrap().custom_mids(),
            Some(&["u1".to_string(), "c1".to_string()][..])
        );

        assert_eq!(
            cfg.create_custom("งาน", vec![]),
            Err(CategoryError::DuplicateName)
        );

        let vip_id = cfg.create_custom("VIP", vec![]).unwrap();
        assert_eq!(vip_id, "custom-2");
        assert_eq!(
            cfg.create_custom("vip", vec![]),
            Err(CategoryError::DuplicateName)
        );

        // Renaming to same name (self) is allowed; renaming to another's name is rejected.
        cfg.rename_custom(&vip_id, "VIP Team").unwrap();
        assert_eq!(cfg.find(&vip_id).unwrap().display_name(), "VIP Team");
        assert_eq!(
            cfg.rename_custom(&vip_id, "งาน"),
            Err(CategoryError::DuplicateName)
        );
        assert_eq!(
            cfg.rename_custom("friends", "Other"),
            Err(CategoryError::BuiltInImmutable)
        );
        assert_eq!(
            cfg.delete_custom("friends"),
            Err(CategoryError::BuiltInImmutable)
        );

        // Toggle membership
        assert!(cfg.toggle_chat_in_custom(&vip_id, "u2").unwrap());
        assert!(cfg.chat_in_custom(&vip_id, "u2"));
        assert!(!cfg.toggle_chat_in_custom(&vip_id, "u2").unwrap());
        assert!(!cfg.chat_in_custom(&vip_id, "u2"));

        // Deleting active custom category falls back to "all"
        assert!(cfg.set_active(&work_id));
        assert_eq!(cfg.active_category_id, work_id);
        cfg.delete_custom(&work_id).unwrap();
        assert_eq!(cfg.active_category_id, "all");
        assert!(cfg.find(&work_id).is_none());
    }

    #[test]
    fn reorder_visibility_and_reset_defaults_preserve_invariants() {
        let mut cfg = ChatCategoriesConfig::default();
        let custom_id = cfg.create_custom("Work", vec!["u1".into()]).unwrap();

        // All at index 0 cannot move; index 1 cannot move up; last cannot move down.
        assert!(!cfg.move_category("all", MoveDirection::Down));
        assert!(!cfg.move_category("friends", MoveDirection::Up));
        assert!(!cfg.move_category(&custom_id, MoveDirection::Down));

        // Move custom up to index 1 (right after All).
        for _ in 0..4 {
            assert!(cfg.move_category(&custom_id, MoveDirection::Up));
        }
        assert!(!cfg.move_category(&custom_id, MoveDirection::Up));
        assert_eq!(cfg.categories[0].id, "all");
        assert_eq!(cfg.categories[1].id, custom_id);

        // All cannot be hidden.
        assert_eq!(
            cfg.set_visible("all", false),
            Err(CategoryError::AllAlwaysVisible)
        );

        // Hiding active category switches active back to all.
        assert!(cfg.set_active("openchat"));
        cfg.set_visible("openchat", false).unwrap();
        assert_eq!(cfg.active_category_id, "all");
        assert!(!cfg.set_active("openchat"));

        // Reset defaults restores 5 built-ins first & visible, preserving custom.
        cfg.reset_defaults();
        let ids: Vec<&str> = cfg.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "all",
                "friends",
                "groups",
                "official_accounts",
                "openchat",
                custom_id.as_str(),
            ]
        );
        assert!(cfg.categories.iter().all(|c| c.visible));
    }

    #[test]
    fn normalize_repairs_corrupted_state() {
        let mut cfg = ChatCategoriesConfig {
            categories: vec![
                ChatCategory {
                    id: "wrong".into(),
                    visible: false,
                    kind: ChatCategoryKind::BuiltIn {
                        builtin: BuiltInCategory::Groups,
                    },
                },
                ChatCategory {
                    id: "dup-groups".into(),
                    visible: true,
                    kind: ChatCategoryKind::BuiltIn {
                        builtin: BuiltInCategory::Groups,
                    },
                },
                ChatCategory {
                    id: "all".into(),
                    visible: false,
                    kind: ChatCategoryKind::BuiltIn {
                        builtin: BuiltInCategory::All,
                    },
                },
                ChatCategory {
                    id: "blank".into(),
                    visible: true,
                    kind: ChatCategoryKind::Custom {
                        name: "   ".into(),
                        chat_mids: vec![],
                    },
                },
                ChatCategory {
                    id: "friends".into(), // collides with built-in ID
                    visible: true,
                    kind: ChatCategoryKind::Custom {
                        name: "  My Folder  ".into(),
                        chat_mids: vec!["u1".into(), "u1".into(), "".into()],
                    },
                },
            ],
            active_category_id: "groups".into(), // hidden
        };

        cfg.normalize();

        assert_eq!(cfg.categories[0].id, "all");
        assert!(cfg.categories[0].visible);
        assert_eq!(cfg.active_category_id, "all");
        // All 5 built-ins exist once + 1 valid custom category = 6
        assert_eq!(cfg.categories.len(), 6);
        let custom = cfg.custom_categories().next().unwrap();
        assert_eq!(custom.display_name(), "My Folder");
        assert_ne!(custom.id, "friends");
        assert_eq!(custom.custom_mids(), Some(&["u1".to_string()][..]));
    }

    #[test]
    fn unread_and_chat_counts_exclude_hidden_chats() {
        let cfg = ChatCategoriesConfig::default();
        let chats = vec![
            make_chat("u1", "dm", 2),
            make_chat("u2", "dm", 5),
            make_chat("c1", "group", 3),
            make_chat("u3", "bot", 1),
            make_chat("m1", "openchat", 4),
        ];
        let is_hidden = |mid: &str| mid == "u2";
        assert_eq!(
            cfg.unread_count(cfg.find("all").unwrap(), &chats, is_hidden),
            10
        );
        assert_eq!(
            cfg.chat_count(cfg.find("all").unwrap(), &chats, is_hidden),
            4
        );
        assert_eq!(
            cfg.unread_count(cfg.find("friends").unwrap(), &chats, is_hidden),
            2
        );
        assert_eq!(
            cfg.chat_count(cfg.find("friends").unwrap(), &chats, is_hidden),
            1
        );
        assert_eq!(
            cfg.unread_count(cfg.find("groups").unwrap(), &chats, is_hidden),
            3
        );
        assert_eq!(
            cfg.unread_count(cfg.find("official_accounts").unwrap(), &chats, is_hidden),
            1
        );
        assert_eq!(
            cfg.unread_count(cfg.find("openchat").unwrap(), &chats, is_hidden),
            4
        );
    }

    #[test]
    fn category_i18n_keys_exist_in_thai_and_english() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let th: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("assets/lang/thai.json")).unwrap(),
        )
        .unwrap();
        let en: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("assets/lang/eng.json")).unwrap(),
        )
        .unwrap();
        let keys = [
            "cat_all",
            "cat_friends",
            "cat_groups",
            "cat_official_accounts",
            "cat_openchat",
            "cat_kind_friend",
            "cat_kind_group",
            "cat_kind_official_account",
            "cat_kind_openchat",
            "cat_manage",
            "cat_manage_short",
            "cat_manage_desc",
            "cat_manage_summary",
            "cat_new",
            "cat_create_title",
            "cat_edit_title",
            "cat_name_label",
            "cat_name_placeholder",
            "cat_select_chats",
            "cat_search_chats",
            "cat_selected_count",
            "cat_clear_selection",
            "cat_save",
            "cat_back",
            "cat_edit",
            "cat_delete",
            "cat_move_up",
            "cat_move_down",
            "cat_show_tab",
            "cat_always_shown",
            "cat_badge_default",
            "cat_badge_custom",
            "cat_chat_count",
            "cat_member_count",
            "cat_empty",
            "cat_reset_defaults",
            "cat_reset_done",
            "cat_created",
            "cat_updated",
            "cat_deleted",
            "cat_delete_confirm_title",
            "cat_delete_confirm_body",
            "cat_delete_confirm_action",
            "chat_categories_menu",
            "cat_assign_title",
            "cat_assign_default_info",
            "cat_assign_empty",
            "cat_quick_add_placeholder",
            "cat_manage_all",
            "cat_no_chats_to_pick",
            "cat_err_empty_name",
            "cat_err_name_too_long",
            "cat_err_duplicate_name",
            "cat_err_not_found",
            "cat_err_builtin_immutable",
            "cat_err_all_visible",
            "settings_chats",
        ];
        for key in keys {
            assert!(
                th.get(key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty()),
                "missing Thai i18n key: {key}"
            );
            assert!(
                en.get(key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty()),
                "missing English i18n key: {key}"
            );
        }
        assert_eq!(th["cat_all"], "รวม");
        assert_eq!(th["cat_friends"], "เพื่อน");
        assert_eq!(th["cat_groups"], "กลุ่ม");
        assert_eq!(th["cat_official_accounts"], "บัญชีทางการ");
        assert_eq!(th["cat_openchat"], "โอเพนแชท");
    }
}
