use wireql::Select;
use wireql_example::schema;

// `posts` is a list of structs: a plain `Vec<String>` says nothing about
// which fields of each post to fetch.
#[derive(Select)]
#[wireql(on = schema::User)]
struct UserCard {
    posts: Vec<String>,
}

fn main() {}
