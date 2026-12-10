use wireql_example::{schema, Backend};

struct Row;

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl Row {
    async fn posts(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn main() {}
