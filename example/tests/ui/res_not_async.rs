use wireql_example::{schema, Backend};

struct Row;

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl Row {
    fn name(&self) -> Result<String, String> {
        Ok(String::new())
    }
}

fn main() {}
