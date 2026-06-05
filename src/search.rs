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
        
        let mut query_chars = query_lower.chars();
        let mut current_search = query_chars.next();
        
        for c in name_lower.chars() {
            if let Some(target) = current_search {
                if c == target {
                    current_search = query_chars.next();
                }
            } else {
                return true; // Match completed
            }
        }
        
        current_search.is_none()
    }
}
