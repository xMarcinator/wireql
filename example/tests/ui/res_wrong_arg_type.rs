use wireql_example::{schema, Backend, PostRow};

struct Row;

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl Row {
    async fn posts(&self, first: String) -> Result<Vec<PostRow>, String> {
        let _ = first;
        Ok(Vec::new())
    }
}

fn main() {}
