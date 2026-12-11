//! The client generated from the API, as a tool or an agent builds it.

use wire_weaver_client::{ClientConfig, Commander, WwClient};

/// A client of a process's filter.
pub struct FilterClient {
    pub cmd: Commander,
}

impl WwClient for FilterClient {
    fn default_config() -> ClientConfig {
        ClientConfig::default()
    }

    fn try_from_cmd(cmd: Commander) -> Result<Self, wire_weaver_client::Error> {
        Ok(Self { cmd })
    }
}

mod api_client {
    wire_weaver::ww_codegen!(
        logweaver_remote_api::LogFilterApi for super::FilterClient,
        client = "std_client",
        impl_local_trait = "logweaver_remote_api::LogFilter",
    );
}
