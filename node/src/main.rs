// Copyright (C) Parity Technologies (UK) Ltd.
// This file is part of Cumulus.
// SPDX-License-Identifier: Apache-2.0

// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// 	http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Polkadot parachain node.

#![warn(missing_docs)]
#![warn(unused_extern_crates)]

mod chain_spec;

use polkadot_omni_node_lib::{CliConfig as CliConfigT, RunConfig, run};

struct CliConfig;

impl CliConfigT for CliConfig {
	fn impl_version() -> String {
		// Report the Ajuna node version (workspace version), not the version of the polkadot-sdk
		// node the omni-node-lib was released with.
		let version = env!("CARGO_PKG_VERSION");
		let commit_hash = env!("SUBSTRATE_CLI_COMMIT_HASH");
		format!("{version}-{commit_hash}")
	}

	fn author() -> String {
		env!("CARGO_PKG_AUTHORS").into()
	}

	fn support_url() -> String {
		"https://github.com/ajuna-network/".into()
	}

	fn copyright_start_year() -> u16 {
		2021
	}
}

fn main() -> color_eyre::eyre::Result<()> {
	color_eyre::install()?;
	let config = RunConfig::new(
		Box::new(chain_spec::RuntimeResolver),
		Box::new(chain_spec::ChainSpecLoader),
	);
	// This enables polkadot-parachain to support additional subcommands like `export-chain-spec`.
	// To add more, extend the `ExtraSubcommands` enum in
	// `cumulus/polkadot-omni-node/lib/src/extra_subcommand` and handle them in
	// `ExtraSubcommands::handle`.
	Ok(run::<CliConfig>(config)?)
}
