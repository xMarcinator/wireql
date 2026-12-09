//! A small blog API: the generated schema module plus an in-memory backend.

use std::cell::RefCell;

/// Code generated from `schema.wql` by `build.rs`.
pub mod schema {
    wireql::include_schema!("schema");
}

use schema::server::{Resolvers, SearchResult};
use schema::Role;

#[derive(Debug, Clone)]
pub struct UserRow {
    pub id: u64,
    pub name: String,
    pub email: Option<String>,
    pub role: Role,
}

#[derive(Debug, Clone)]
pub struct PostRow {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub author_id: u64,
    pub tags: Vec<String>,
}

/// An in-memory "database".
pub struct Backend {
    users: Vec<UserRow>,
    posts: RefCell<Vec<PostRow>>,
}

impl Backend {
    pub fn sample() -> Self {
        let user = |id, name: &str, email: Option<&str>, role| UserRow {
            id,
            name: name.into(),
            email: email.map(Into::into),
            role,
        };
        let post = |id, title: &str, author_id, tags: &[&str]| PostRow {
            id,
            title: title.into(),
            body: format!("Body of {title}"),
            author_id,
            tags: tags.iter().map(|t| t.to_string()).collect(),
        };
        Backend {
            users: vec![
                user(1, "Ada", Some("ada@example.com"), Role::Admin),
                user(2, "Linus", None, Role::Member),
                user(3, "Rust Fan", Some("hidden@example.com"), Role::Member),
            ],
            posts: RefCell::new(vec![
                post(1, "Binary formats", 1, &["wire", "rust"]),
                post(2, "Why Rust", 1, &["rust"]),
                post(3, "Kernel notes", 2, &[]),
            ]),
        }
    }
}

type R<T> = Result<T, String>;

impl Resolvers for Backend {
    type User = UserRow;
    type Post = PostRow;

    fn user_id(&self, parent: &UserRow) -> R<u64> {
        Ok(parent.id)
    }

    fn user_name(&self, parent: &UserRow) -> R<String> {
        Ok(parent.name.clone())
    }

    fn user_email(&self, parent: &UserRow) -> R<Option<String>> {
        // Shows a field error: the field comes back null with an error attached.
        if parent.id == 3 {
            return Err("email is private".into());
        }
        Ok(parent.email.clone())
    }

    fn user_role(&self, parent: &UserRow) -> R<Role> {
        Ok(parent.role)
    }

    fn user_posts(&self, parent: &UserRow, first: u32) -> R<Vec<PostRow>> {
        let posts = self.posts.borrow();
        Ok(posts.iter().filter(|p| p.author_id == parent.id).take(first as usize).cloned().collect())
    }

    fn post_id(&self, parent: &PostRow) -> R<u64> {
        Ok(parent.id)
    }

    fn post_title(&self, parent: &PostRow) -> R<String> {
        Ok(parent.title.clone())
    }

    fn post_body(&self, parent: &PostRow) -> R<String> {
        Ok(parent.body.clone())
    }

    fn post_author(&self, parent: &PostRow) -> R<UserRow> {
        self.users.iter().find(|u| u.id == parent.author_id).cloned().ok_or_else(|| "author not found".to_string())
    }

    fn post_tags(&self, parent: &PostRow) -> R<Vec<String>> {
        Ok(parent.tags.clone())
    }

    fn query_user(&self, id: u64) -> R<Option<UserRow>> {
        Ok(self.users.iter().find(|u| u.id == id).cloned())
    }

    fn query_users(&self) -> R<Vec<UserRow>> {
        Ok(self.users.clone())
    }

    fn query_search(&self, text: String) -> R<Vec<SearchResult<Self>>> {
        let text = text.to_lowercase();
        let users = self.users.iter().filter(|u| u.name.to_lowercase().contains(&text)).cloned().map(SearchResult::User);
        let posts = self.posts.borrow();
        let posts = posts.iter().filter(|p| p.title.to_lowercase().contains(&text)).cloned().map(SearchResult::Post);
        Ok(users.chain(posts).collect())
    }

    fn mutation_create_post(&self, author_id: u64, title: String, body: String) -> R<PostRow> {
        if !self.users.iter().any(|u| u.id == author_id) {
            return Err(format!("no user with id {author_id}"));
        }
        let mut posts = self.posts.borrow_mut();
        let post = PostRow { id: posts.len() as u64 + 1, title, body, author_id, tags: Vec::new() };
        posts.push(post.clone());
        Ok(post)
    }
}
