use compallm_utils::input;
use validify::{Validate, ValidationErrors};

use crate::catalog::{configuration::Authentication, configuration_validation::headers};

use super::{IntegratedModel, IntegratedProvider};

pub(super) use crate::catalog::configuration_validation::invalid;

impl Validate for IntegratedProvider {
    fn validate(&self) -> Result<(), ValidationErrors> {
        if self.organization_id() == 0 || input::nonblank(&self.name).is_err() {
            return Err(invalid("invalid_provider"));
        }
        let catalog = self.catalog();
        catalog.connection.validate()?;
        if self.credential().is_none()
            && catalog.connection.authentication != Some(Authentication::None)
        {
            return Err(invalid("missing_provider_credential"));
        }
        if catalog
            .config_url
            .as_deref()
            .is_some_and(|url| input::base_url(url).is_err())
        {
            return Err(invalid("invalid_provider_discovery_url"));
        }
        headers(&catalog.headers)?;
        Ok(())
    }
}

impl Validate for IntegratedModel {
    fn validate(&self) -> Result<(), ValidationErrors> {
        self.catalog().validate_installation()
    }
}
