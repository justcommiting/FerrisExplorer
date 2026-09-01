#[derive(Clone, Debug, PartialEq)]
pub enum SortColumn {
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SortDirection {
    Ascending,
    Descending,
}
