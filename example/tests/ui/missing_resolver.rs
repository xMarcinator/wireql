use wireql_example::schema::{self, server, Role};

struct Ctx;

#[derive(Clone, wireql::Object)]
#[wireql(on = schema::User)]
struct U {
    id: u64,
    name: String,
    role: Role,
}

#[derive(Clone, wireql::Object)]
#[wireql(on = schema::Post)]
struct P {
    id: u64,
    title: String,
    body: String,
    author: U,
    tags: Vec<String>,
}

#[wireql::resolvers(on = schema::User, ctx = Ctx)]
impl U {
    async fn posts(&self) -> Result<Vec<P>, String> {
        Ok(Vec::new())
    }
}

// `User.email` has no resolver.
impl server::Types for Ctx {
    type User = U;
    type Post = P;
}

fn main() {}
