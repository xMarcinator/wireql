//! The blog API, defined in Rust.
//!
//! This crate is the contract. A server depends on it and implements
//! [`server::Resolvers`]; a client depends on it and builds requests with
//! the selectors ([`user`], [`post`], [`query`], ..). There is no schema
//! file and no build script.

#[wireql::schema]
pub mod api {
    pub enum Role {
        #[id(1)]
        Admin,
        #[id(2)]
        Member,
    }

    pub struct User {
        #[id(1)]
        id: u64,
        #[id(2)]
        name: String,
        #[id(3)]
        email: Option<String>,
        #[id(4)]
        role: Role,
        // A field with arguments is written as a function type.
        #[id(5)]
        posts: fn(#[id(1)] #[default(10)] first: u32) -> Vec<Post>,
    }

    pub struct Post {
        #[id(1)]
        id: u64,
        #[id(2)]
        title: String,
        #[id(3)]
        body: String,
        #[id(4)]
        author: User,
        #[id(5)]
        tags: Vec<String>,
    }

    // An enum whose variants hold structs is a union.
    pub enum SearchResult {
        #[id(1)]
        User(User),
        #[id(2)]
        Post(Post),
    }

    pub struct Query {
        #[id(1)]
        user: fn(#[id(1)] id: u64) -> Option<User>,
        #[id(2)]
        users: Vec<User>,
        #[id(3)]
        search: fn(#[id(1)] text: String) -> Vec<SearchResult>,
    }

    // An input: a struct that is sent as an argument.
    #[input]
    pub struct NewPost {
        #[id(1)]
        author_id: u64,
        #[id(2)]
        title: String,
        #[id(3)]
        #[default("")]
        body: String,
        #[id(4)]
        tags: Option<Vec<String>>,
    }

    pub struct Mutation {
        #[id(1)]
        create_post: fn(#[id(1)] post: NewPost) -> Post,
    }

    // Each field of `Subscription` is a stream of its type.
    pub struct Subscription {
        #[id(1)]
        countdown: fn(#[id(1)] from: u32) -> u32,
    }
}

pub use api::*;
