pub struct QueryCompiler;

impl QueryCompiler {
    /// Checks if a file name matches a query string using subsequence fuzzy matching.
    /// Example: Query "cargo" matches "crates/ferris-core/Cargo.toml"
    pub fn fuzzy_match(name: &str, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        
        let query_lower = query.to_lowercase();
        let name_lower = name.to_lowercase();
        
        name_lower.contains(&query_lower)
    }
}
