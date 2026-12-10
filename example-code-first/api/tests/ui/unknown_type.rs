#[wireql::schema]
pub mod api {
    pub struct Query {
        #[id(1)]
        item: Item,
    }
}

fn main() {}
