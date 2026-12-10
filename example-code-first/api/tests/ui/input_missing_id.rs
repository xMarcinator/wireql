#[wireql::schema]
pub mod api {
    #[input]
    pub struct NewItem {
        name: String,
    }

    pub struct Mutation {
        #[id(1)]
        create: fn(#[id(1)] item: NewItem) -> u32,
    }
}

fn main() {}
