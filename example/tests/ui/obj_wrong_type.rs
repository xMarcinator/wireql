use wireql_example::schema;

#[derive(Clone, wireql::Object)]
#[wireql(on = schema::User)]
struct Row {
    name: u32,
}

fn main() {}
