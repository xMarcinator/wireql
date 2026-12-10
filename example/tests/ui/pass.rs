use wireql::Select;
use wireql_example::schema;

#[derive(Select)]
#[wireql(on = schema::Post)]
struct PostTitle {
    title: String,
}

#[derive(Select)]
#[wireql(on = schema::User)]
struct UserCard {
    name: String,
    email: Option<String>,
    #[wireql(field = posts, args(first = 2))]
    recent: Vec<PostTitle>,
}

fn main() {
    let _ = schema::query(schema::query::user(1, UserCard::select()));
}
