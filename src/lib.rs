mod mul_div;

use near_contract_standards::fungible_token::{
    core::FungibleTokenCore,
    core_impl::FungibleToken,
    metadata::{FungibleTokenMetadata, FungibleTokenMetadataProvider, FT_METADATA_SPEC},
    FungibleTokenResolver,
};
use near_contract_standards::storage_management::StorageManagement;
use near_sdk::borsh::{self, BorshDeserialize, BorshSerialize};
use near_sdk::json_types::U128;
use near_sdk::{
    env, near_bindgen, AccountId, Gas, NearToken, PanicOnDefault, Promise, PromiseOrValue,
};

use crate::mul_div::{mul_div, Rounding};

const GAS_FOR_FT_TRANSFER: Gas = Gas::from_tgas(30);

#[near_bindgen]
#[derive(BorshDeserialize, BorshSerialize, PanicOnDefault)]
pub struct ERC4626Vault {
    pub token: FungibleToken,        // Vault shares (NEP-141)
    metadata: FungibleTokenMetadata, // Metadata for shares
    asset: AccountId,                // Underlying asset (NEP-141)
    total_assets: u128,              // Total managed assets
    owner: AccountId,                // Vault owner
    deposits_paused: bool,
    withdrawals_paused: bool,
}

#[near_bindgen]
impl ERC4626Vault {
    #[init]
    pub fn new(
        asset: AccountId,
        name: String,
        symbol: String,
        decimals: u8,
        icon: Option<String>,
    ) -> Self {
        Self {
            token: FungibleToken::new(b"s"),
            metadata: FungibleTokenMetadata {
                spec: FT_METADATA_SPEC.to_string(),
                name,
                symbol,
                icon,
                reference: None,
                reference_hash: None,
                decimals,
            },
            asset,
            total_assets: 0,
            owner: env::predecessor_account_id(),
            deposits_paused: false,
            withdrawals_paused: false,
        }
    }

    // ===== View Functions =====
    pub fn asset(&self) -> AccountId {
        self.asset.clone()
    }

    pub fn total_assets(&self) -> U128 {
        U128(self.total_assets)
    }

    pub fn convert_to_shares(&self, assets: U128) -> U128 {
        U128(self.convert_to_shares_internal(assets.0, Rounding::Down))
    }

    pub fn convert_to_assets(&self, shares: U128) -> U128 {
        U128(self.convert_to_assets_internal(shares.0, Rounding::Down))
    }

    pub fn max_deposit(&self) -> U128 {
        if self.deposits_paused {
            U128(0)
        } else {
            U128(u128::MAX)
        }
    }

    pub fn max_withdraw(&self, owner: AccountId) -> U128 {
        if self.withdrawals_paused {
            U128(0)
        } else {
            self.convert_to_assets(self.token.ft_balance_of(owner))
        }
    }

    // ===== Deposit & Withdraw =====

    /// ✅ Entry point: deposit (calls ft_transfer_call on the FT contract)
    #[payable]
    pub fn deposit(&mut self, assets: U128) -> Promise {
        assert!(!self.deposits_paused, "Deposits are paused");

        // User calls deposit; vault requests the FT contract to transfer tokens
        Promise::new(self.asset.clone()).function_call(
            "ft_transfer_call".to_string(),
            format!(
                r#"{{"receiver_id": "{}", "amount": "{}", "msg": ""}}"#,
                env::current_account_id(),
                assets.0
            )
            .into_bytes(),
            NearToken::from_yoctonear(1), // 1 yoctoNEAR for security
            GAS_FOR_FT_TRANSFER,
        )
    }

    /// ✅ Entry point: redeem vault shares for underlying assets
    pub fn redeem(&mut self, shares: U128, receiver: AccountId, owner: AccountId) -> Promise {
        assert!(!self.withdrawals_paused, "Withdrawals are paused");
        assert_eq!(
            env::predecessor_account_id(),
            owner,
            "Only owner can redeem"
        );

        let assets = self.convert_to_assets(shares).0;

        // Burn shares
        self.token.internal_withdraw(&owner, shares.0);
        self.total_assets -= assets;

        // Transfer underlying assets
        self.internal_transfer_assets(receiver, assets)
    }

    // ===== Internal Helpers =====

    fn internal_transfer_assets(&self, receiver_id: AccountId, amount: u128) -> Promise {
        Promise::new(self.asset.clone()).function_call(
            "ft_transfer".to_string(),
            format!(
                r#"{{"receiver_id": "{}", "amount": "{}"}}"#,
                receiver_id, amount
            )
            .into_bytes(),
            NearToken::from_yoctonear(1),
            GAS_FOR_FT_TRANSFER,
        )
    }

    fn convert_to_shares_internal(&self, assets: u128, rounding: Rounding) -> u128 {
        let total_supply = self.token.ft_total_supply().0;
        let decimals_offset = 0u32;

        let supply_adj = total_supply + 10u128.pow(decimals_offset);
        let assets_adj = self.total_assets + 1;

        mul_div(assets, supply_adj, assets_adj, rounding)
    }

    fn convert_to_assets_internal(&self, shares: u128, rounding: Rounding) -> u128 {
        let total_supply = self.token.ft_total_supply().0;
        let decimals_offset = 0u32;

        let supply_adj = total_supply + 10u128.pow(decimals_offset);
        let assets_adj = self.total_assets + 1;

        mul_div(shares, assets_adj, supply_adj, rounding)
    }

    // ===== Auto-deposit via FT transfer =====

    /// Handles deposits when users call `ft_transfer_call` directly on the FT contract
    pub fn ft_on_transfer(&mut self, sender_id: AccountId, amount: U128, _msg: String) -> U128 {
        assert_eq!(
            env::predecessor_account_id(),
            self.asset,
            "Only the underlying asset can be deposited"
        );

        let shares = self.convert_to_shares(amount).0;

        // Mint vault shares to sender
        self.token.internal_deposit(&sender_id, shares);
        self.total_assets += amount.0;

        0.into() // Accept all tokens
    }

    // ===== Admin Functions =====
    pub fn set_deposits_paused(&mut self, paused: bool) {
        assert_eq!(env::predecessor_account_id(), self.owner, "Only owner");
        self.deposits_paused = paused;
    }

    pub fn set_withdrawals_paused(&mut self, paused: bool) {
        assert_eq!(env::predecessor_account_id(), self.owner, "Only owner");
        self.withdrawals_paused = paused;
    }
}

// ===== Implement Fungible Token Traits for Vault Shares =====
#[near_bindgen]
impl FungibleTokenCore for ERC4626Vault {
    #[payable]
    fn ft_transfer(&mut self, receiver_id: AccountId, amount: U128, memo: Option<String>) {
        self.token.ft_transfer(receiver_id, amount, memo)
    }

    #[payable]
    fn ft_transfer_call(
        &mut self,
        receiver_id: AccountId,
        amount: U128,
        memo: Option<String>,
        msg: String,
    ) -> PromiseOrValue<U128> {
        self.token.ft_transfer_call(receiver_id, amount, memo, msg)
    }

    fn ft_total_supply(&self) -> U128 {
        self.token.ft_total_supply()
    }

    fn ft_balance_of(&self, account_id: AccountId) -> U128 {
        self.token.ft_balance_of(account_id)
    }
}

#[near_bindgen]
impl FungibleTokenResolver for ERC4626Vault {
    #[private]
    fn ft_resolve_transfer(
        &mut self,
        sender_id: AccountId,
        receiver_id: AccountId,
        amount: U128,
    ) -> U128 {
        self.token
            .ft_resolve_transfer(sender_id, receiver_id, amount)
    }
}

#[near_bindgen]
impl StorageManagement for ERC4626Vault {
    #[payable]
    fn storage_deposit(
        &mut self,
        account_id: Option<AccountId>,
        registration_only: Option<bool>,
    ) -> near_contract_standards::storage_management::StorageBalance {
        self.token.storage_deposit(account_id, registration_only)
    }

    #[payable]
    fn storage_withdraw(
        &mut self,
        amount: Option<NearToken>,
    ) -> near_contract_standards::storage_management::StorageBalance {
        self.token.storage_withdraw(amount)
    }

    fn storage_balance_bounds(
        &self,
    ) -> near_contract_standards::storage_management::StorageBalanceBounds {
        self.token.storage_balance_bounds()
    }

    fn storage_balance_of(
        &self,
        account_id: AccountId,
    ) -> Option<near_contract_standards::storage_management::StorageBalance> {
        self.token.storage_balance_of(account_id)
    }

    #[payable]
    fn storage_unregister(&mut self, force: Option<bool>) -> bool {
        self.token.storage_unregister(force)
    }
}

#[near_bindgen]
impl FungibleTokenMetadataProvider for ERC4626Vault {
    fn ft_metadata(&self) -> FungibleTokenMetadata {
        self.metadata.clone()
    }
}
