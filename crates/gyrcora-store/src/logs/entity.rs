pub mod record {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_records")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub side: String,
        pub user_id: Option<String>,
        pub key_id: Option<String>,
        pub organization_id: Option<String>,
        pub grant_id: Option<String>,
        #[sea_orm(indexed)]
        pub connection_id: Option<String>,
        pub started_at_ms: i64,
        #[sea_orm(indexed)]
        pub ended_at_ms: Option<i64>,
        // Copies from `data` to filter by. A null outcome marks a row that was
        // written before these columns existed.
        pub operation: Option<String>,
        pub model: Option<String>,
        pub provider: Option<String>,
        pub credential_id: Option<String>,
        pub outcome: Option<String>,
        pub status: Option<i32>,
        pub data: String,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod link {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_links")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub downstream_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        #[sea_orm(indexed)]
        pub upstream_id: String,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod blob {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_blobs")]
    /// Holds inline `data` or names an `object`.
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: Vec<u8>,
        pub compressed: bool,
        /// Before compression. Media is stored as it is.
        pub raw_size: Option<i64>,
        pub data: Option<Vec<u8>>,
        pub object: Option<String>,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod blob_ref {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_blob_refs")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub parent_id: Vec<u8>,
        #[sea_orm(primary_key, auto_increment = false)]
        #[sea_orm(indexed)]
        pub child_id: Vec<u8>,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::blob::Entity",
            from = "Column::ParentId",
            to = "super::blob::Column::Id",
            on_delete = "Cascade"
        )]
        Parent,
        #[sea_orm(
            belongs_to = "super::blob::Entity",
            from = "Column::ChildId",
            to = "super::blob::Column::Id"
        )]
        Child,
    }

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod body {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_bodies")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub record_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub direction: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub turn: i64,
        pub state: String,
        pub size: i64,
        #[sea_orm(indexed)]
        pub root_id: Option<Vec<u8>>,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::record::Entity",
            from = "Column::RecordId",
            to = "super::record::Column::Id",
            on_delete = "Cascade"
        )]
        Record,
        #[sea_orm(
            belongs_to = "super::blob::Entity",
            from = "Column::RootId",
            to = "super::blob::Column::Id"
        )]
        Root,
    }

    impl ActiveModelBehavior for ActiveModel {}
}

/// The parts of a body after the first one, which is in `body`.
pub mod segment {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_segments")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub record_id: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub direction: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub turn: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub segment: i64,
        pub state: String,
        pub size: i64,
        #[sea_orm(indexed)]
        pub root_id: Option<Vec<u8>>,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::record::Entity",
            from = "Column::RecordId",
            to = "super::record::Column::Id",
            on_delete = "Cascade"
        )]
        Record,
        #[sea_orm(
            belongs_to = "super::blob::Entity",
            from = "Column::RootId",
            to = "super::blob::Column::Id"
        )]
        Root,
    }

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod garbage {
    use sea_orm::entity::prelude::*;

    #[derive(Debug, Clone, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "gyrcora_log_garbage")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub object: String,
        pub delete_after_ms: i64,
        pub claimed: bool,
    }

    #[derive(Debug, Clone, Copy, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
