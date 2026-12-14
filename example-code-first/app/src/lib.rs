//! An in-memory backend for the API defined in the `blog-api` package.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use blog_api::server::{Resolvers, SearchResult};
use blog_api::{NewPost, Role};
use wireql::Loader;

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

struct Data {
    users: Vec<UserRow>,
    posts: Mutex<Vec<PostRow>>,
    /// Every batched lookup made so far: which loader, and how many keys.
    lookups: Mutex<Vec<(&'static str, usize)>>,
}

/// The data, plus one loader per kind of nested lookup. Resolvers that run
/// at the same time hand their keys to the same loader, which fetches them
/// in one call.
pub struct Backend {
    data: Arc<Data>,
    posts_by_author: Loader<u64, Vec<PostRow>>,
    user_by_id: Loader<u64, UserRow>,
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
        let data = Arc::new(Data {
            users: vec![
                user(1, "Ada", Some("ada@example.com"), Role::Admin),
                user(2, "Linus", None, Role::Member),
            ],
            posts: Mutex::new(vec![
                post(1, "Binary formats", 1, &["wire", "rust"]),
                post(2, "Why Rust", 1, &["rust"]),
                post(3, "Kernel notes", 2, &[]),
            ]),
            lookups: Mutex::new(Vec::new()),
        });

        // One call for the posts of many authors. A real backend would run
        // `SELECT .. WHERE author_id IN (..)` here.
        let db = data.clone();
        let posts_by_author = Loader::new(move |author_ids: Vec<u64>| {
            let db = db.clone();
            async move {
                db.lookups.lock().unwrap().push(("posts_by_author", author_ids.len()));
                let mut found: HashMap<u64, Vec<PostRow>> = HashMap::new();
                for post in db.posts.lock().unwrap().iter().filter(|p| author_ids.contains(&p.author_id)) {
                    found.entry(post.author_id).or_default().push(post.clone());
                }
                Ok(found)
            }
        });

        let db = data.clone();
        let user_by_id = Loader::new(move |ids: Vec<u64>| {
            let db = db.clone();
            async move {
                db.lookups.lock().unwrap().push(("user_by_id", ids.len()));
                Ok(db.users.iter().filter(|u| ids.contains(&u.id)).map(|u| (u.id, u.clone())).collect())
            }
        });

        Backend { data, posts_by_author, user_by_id }
    }

    /// The batched lookups made so far, then forgotten.
    pub fn take_lookups(&self) -> Vec<(&'static str, usize)> {
        std::mem::take(&mut *self.data.lookups.lock().unwrap())
    }
}

type R<T> = Result<T, String>;

impl Resolvers for Backend {
    type User = UserRow;
    type Post = PostRow;

    async fn user_id(&self, parent: &UserRow) -> R<u64> {
        Ok(parent.id)
    }

    async fn user_name(&self, parent: &UserRow) -> R<String> {
        Ok(parent.name.clone())
    }

    async fn user_email(&self, parent: &UserRow) -> R<Option<String>> {
        Ok(parent.email.clone())
    }

    async fn user_role(&self, parent: &UserRow) -> R<Role> {
        Ok(parent.role)
    }

    async fn user_posts(&self, parent: &UserRow, first: u32) -> R<Vec<PostRow>> {
        // Joins a batch with every other `User.posts` being resolved right now.
        let posts = self.posts_by_author.load(parent.id).await?.unwrap_or_default();
        Ok(posts.into_iter().take(first as usize).collect())
    }

    async fn post_id(&self, parent: &PostRow) -> R<u64> {
        Ok(parent.id)
    }

    async fn post_title(&self, parent: &PostRow) -> R<String> {
        Ok(parent.title.clone())
    }

    async fn post_body(&self, parent: &PostRow) -> R<String> {
        Ok(parent.body.clone())
    }

    async fn post_author(&self, parent: &PostRow) -> R<UserRow> {
        self.user_by_id.load(parent.author_id).await?.ok_or_else(|| "author not found".to_string())
    }

    async fn post_tags(&self, parent: &PostRow) -> R<Vec<String>> {
        Ok(parent.tags.clone())
    }

    async fn query_user(&self, id: u64) -> R<Option<UserRow>> {
        Ok(self.data.users.iter().find(|u| u.id == id).cloned())
    }

    async fn query_users(&self) -> R<Vec<UserRow>> {
        Ok(self.data.users.clone())
    }

    async fn query_search(&self, text: String) -> R<Vec<SearchResult<Self>>> {
        let text = text.to_lowercase();
        let users = self.data.users.iter().filter(|u| u.name.to_lowercase().contains(&text)).cloned().map(SearchResult::User);
        let posts = self.data.posts.lock().unwrap();
        let posts = posts.iter().filter(|p| p.title.to_lowercase().contains(&text)).cloned().map(SearchResult::Post);
        Ok(users.chain(posts).collect())
    }

    async fn mutation_create_post(&self, post: NewPost) -> R<PostRow> {
        // `post.body` already holds its default when the client left it out.
        let NewPost { author_id, title, body, tags } = post;
        if !self.data.users.iter().any(|u| u.id == author_id) {
            return Err(format!("no user with id {author_id}"));
        }
        let mut posts = self.data.posts.lock().unwrap();
        let post = PostRow { id: posts.len() as u64 + 1, title, body, author_id, tags: tags.unwrap_or_default() };
        posts.push(post.clone());
        Ok(post)
    }

    /// A subscription field returns a stream; here one that ends by itself.
    async fn subscription_countdown(&self, from: u32) -> R<wireql::EventStream<u32>> {
        Ok(wireql::events(futures_util::stream::iter((0..=from).rev().map(Ok))))
    }
}
