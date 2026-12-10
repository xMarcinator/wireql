use wireql_example::schema;

#[derive(Clone, wireql::Object)]
#[wireql(on = schema::User)]
struct Row {
    #[wireql(field = nope)]
    name: String,
}

fn main() {}
