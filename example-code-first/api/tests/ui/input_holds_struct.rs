#[wireql::schema]
pub mod api {
    pub struct Item {
        #[id(1)]
        name: String,
    }

    // An input is sent by the client; `Item` is something only a server returns.
    #[input]
    pub struct NewItem {
        #[id(1)]
        like: Item,
    }

    pub struct Mutation {
        #[id(1)]
        create: fn(#[id(1)] item: NewItem) -> u32,
    }
}

fn main() {}
