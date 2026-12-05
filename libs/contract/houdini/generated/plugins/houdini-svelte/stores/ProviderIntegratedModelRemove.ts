import artifact from '$houdini/artifacts/ProviderIntegratedModelRemove.js'
import type { ProviderIntegratedModelRemove$result, ProviderIntegratedModelRemove$input, ProviderIntegratedModelRemove$optimistic } from '$houdini/artifacts/ProviderIntegratedModelRemove.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class ProviderIntegratedModelRemoveStore extends MutationStore<ProviderIntegratedModelRemove$result, ProviderIntegratedModelRemove$input, ProviderIntegratedModelRemove$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
