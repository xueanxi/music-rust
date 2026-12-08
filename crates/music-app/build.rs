fn main() {
    #[cfg(windows)]
    {
        embed_resource::compile("app.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("compile the Windows icon and version resources");
    }
}
