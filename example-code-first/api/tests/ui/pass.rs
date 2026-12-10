#[wireql::schema]
pub mod api {
    pub struct Item {
        #[id(1)]
        name: String,
    }

    pub struct Query {
        #[id(1)]
        item: fn(#[id(1)] id: u64) -> Option<Item>,
    }
}

fn main() {
    let _ = api::query(api::query::item(1, api::item::name()));
}
