//! A small blog API: the generated schema module plus an in-memory backend.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::stream;
use tokio::sync::broadcast;
use wireql::{EventStream, Loader};

/// Code generated from `schema.wql` by `build.rs`.
pub mod schema {
    wireql::include_schema!("schema");
}

use schema::server::{self, SearchResultOf};
use schema::{NewPost, Role};

/// The value behind schema struct `User`. Its members resolve the schema
/// fields of the same name; the rest are in the `resolvers` block below.
#[derive(Debug, Clone, wireql::Object)]
#[wireql(on = schema::User)]
pub struct UserRow {
    pub id: u64,
    pub name: String,
    /// Has a resolver of its own, which can refuse.
    #[wireql(skip)]
    pub email: Option<String>,
    pub role: Role,
}

/// The value behind schema struct `Post`.
#[derive(Debug, Clone, wireql::Object)]
#[wireql(on = schema::Post)]
pub struct PostRow {
    pub id: u64,
    pub title: String,
    pub body: String,
    /// Not a schema field: `Post.author` is resolved from it.
    #[wireql(skip)]
    pub author_id: u64,
    pub tags: Vec<String>,
}

/// The in-memory "database". Loaders hold a reference to it.
struct Data {
    users: Vec<UserRow>,
    posts: Mutex<Vec<PostRow>>,
    /// Every post created from now on, for `subscription { postCreated }`.
    created: broadcast::Sender<PostRow>,
    /// Every batched lookup made so far: which loader, and how many keys.
    lookups: Mutex<Vec<(&'static str, usize)>>,
}

/// The server state: the data, plus one loader per kind of nested lookup.
///
/// Fields are resolved concurrently, so when a query asks for the posts of
/// many users, every `User.posts` resolver hands its user id to the same
/// loader, and the loader fetches them all in one call.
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
        Self::new(
            vec![
                user(1, "Ada", Some("ada@example.com"), Role::Admin),
                user(2, "Linus", None, Role::Member),
                user(3, "Rust Fan", Some("hidden@example.com"), Role::Member),
            ],
            vec![
                post(1, "Binary formats", 1, &["wire", "rust"]),
                post(2, "Why Rust", 1, &["rust"]),
                post(3, "Kernel notes", 2, &[]),
            ],
        )
    }

    /// `count` users with two posts each, to show batching on a long list.
    pub fn large(count: u64) -> Self {
        let users = (1..=count)
            .map(|id| UserRow { id, name: format!("user{id}"), email: None, role: Role::Member })
            .collect();
        let posts = (1..=count * 2)
            .map(|id| PostRow {
                id,
                title: format!("post{id}"),
                body: String::new(),
                author_id: id.div_ceil(2),
                tags: Vec::new(),
            })
            .collect();
        Self::new(users, posts)
    }

    fn new(users: Vec<UserRow>, posts: Vec<PostRow>) -> Self {
        let data = Arc::new(Data {
            users,
            posts: Mutex::new(posts),
            created: broadcast::channel(64).0,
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

/// `Backend` is the context: every resolver can reach it as `ctx`.
impl server::Types for Backend {
    type User = UserRow;
    type Post = PostRow;
}

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl UserRow {
    async fn email(&self) -> R<Option<String>> {
        // Shows a field error: the field comes back null with an error attached.
        if self.id == 3 {
            return Err("email is private".into());
        }
        Ok(self.email.clone())
    }

    async fn posts(&self, ctx: &Backend, first: u32) -> R<Vec<PostRow>> {
        // Joins a batch with every other `User.posts` being resolved right now.
        let posts = ctx.posts_by_author.load(self.id).await?.unwrap_or_default();
        Ok(posts.into_iter().take(first as usize).collect())
    }
}

#[wireql::resolvers(on = schema::Post, ctx = Backend)]
impl PostRow {
    async fn author(&self, ctx: &Backend) -> R<UserRow> {
        ctx.user_by_id.load(self.author_id).await?.ok_or_else(|| "author not found".to_string())
    }
}

/// Root fields are resolved by the context itself.
#[wireql::resolvers(on = schema::Query, ctx = Backend)]
impl Backend {
    async fn user(&self, id: u64) -> R<Option<UserRow>> {
        Ok(self.data.users.iter().find(|u| u.id == id).cloned())
    }

    async fn users(&self) -> R<Vec<UserRow>> {
        Ok(self.data.users.clone())
    }

    async fn search(&self, text: String) -> R<Vec<SearchResultOf<Backend>>> {
        let text = text.to_lowercase();
        let users = self.data.users.iter().filter(|u| u.name.to_lowercase().contains(&text)).cloned().map(SearchResultOf::User);
        let posts = self.data.posts.lock().unwrap();
        let posts = posts.iter().filter(|p| p.title.to_lowercase().contains(&text)).cloned().map(SearchResultOf::Post);
        Ok(users.chain(posts).collect())
    }
}

#[wireql::resolvers(on = schema::Mutation, ctx = Backend)]
impl Backend {
    async fn create_post(&self, post: NewPost) -> R<PostRow> {
        // `post.body` already holds its default when the client left it out.
        let NewPost { author_id, title, body, tags } = post;
        if !self.data.users.iter().any(|u| u.id == author_id) {
            return Err(format!("no user with id {author_id}"));
        }
        let mut posts = self.data.posts.lock().unwrap();
        let post = PostRow { id: posts.len() as u64 + 1, title, body, author_id, tags: tags.unwrap_or_default() };
        posts.push(post.clone());
        // Nobody listening is not an error.
        let _ = self.data.created.send(post.clone());
        Ok(post)
    }
}

/// A subscription field returns a stream of the field's type. Each event is
/// completed like a query result: `Post.author` resolves per event.
#[wireql::resolvers(on = schema::Subscription, ctx = Backend)]
impl Backend {
    async fn post_created(&self, author_id: Option<u64>) -> R<EventStream<PostRow>> {
        let created = self.data.created.subscribe();
        Ok(wireql::events(stream::unfold(created, move |mut created| async move {
            loop {
                match created.recv().await {
                    Ok(post) if author_id.is_none_or(|id| id == post.author_id) => return Some((Ok(post), created)),
                    // Another author's post, or events missed by a slow subscriber.
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        })))
    }
}
