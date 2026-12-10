use wireql_example::{schema, Backend, PostRow};

#[derive(Clone, wireql::Object)]
#[wireql(on = schema::User)]
struct Row {
    id: u64,
    #[wireql(field = name)]
    display: String,
    #[wireql(skip)]
    secret: u8,
}

#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl Row {
    // Arguments are optional: this resolver ignores `first`.
    async fn posts(&self, ctx: &Backend) -> Result<Vec<PostRow>, String> {
        let _ = (ctx, self.secret);
        Ok(Vec::new())
    }
}

fn main() {}
