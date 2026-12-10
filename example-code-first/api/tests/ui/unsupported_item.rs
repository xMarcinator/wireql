#[wireql::schema]
pub mod api {
    pub struct Query {
        #[id(1)]
        name: String,
    }

    pub fn helper() {}
}

fn main() {}
