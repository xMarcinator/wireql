use wireql::Select;
use wireql_example::schema;

#[derive(Select)]
#[wireql(on = schema::User)]
struct UserCard {
    nickname: String,
}

fn main() {}
