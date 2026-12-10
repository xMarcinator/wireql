use wireql_example::{schema, Backend, PostRow};

struct Row;

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl Row {
    async fn posts(&self, frist: u32) -> Result<Vec<PostRow>, String> {
        let _ = frist;
        Ok(Vec::new())
    }
}

fn main() {}
