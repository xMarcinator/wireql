#[wireql::schema]
pub mod api {
    pub struct Query {
        #[id(1)]
        name: String,
        #[id(1)]
        title: String,
    }
}

fn main() {}
