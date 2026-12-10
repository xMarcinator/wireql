use wireql_example::{schema, Backend};

struct Row;

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl Row {
    async fn nickname(&self) -> Result<String, String> {
        Ok(String::new())
    }
}

fn main() {}
