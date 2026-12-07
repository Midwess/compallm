import type { ProviderCreateFromCatalogInput } from "$houdini/graphql/inputs";
const artifact = {
    "name": "ProviderProviderCreate",
    "kind": "HoudiniMutation",
    "hash": "4c9de540e7e903f60b1ba7cc3391c71fbd51f2186666c83377b9fc2d69e21d50",
    "raw": `mutation ProviderProviderCreate($providerCreateInput: ProviderCreateFromCatalogInput!) {
    integratedProviderCreate(input: $providerCreateInput) {
        node {
            id
            name
            catalog {
                logoUrl
                __typename
            }
            __typename
        }
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedProviderCreate": {
                "type": "IntegratedProviderPayload",
                "keyRaw": "integratedProviderCreate(input: $providerCreateInput)",

                "selection": {
                    "fields": {
                        "node": {
                            "type": "IntegratedProvider",
                            "keyRaw": "node",

                            "selection": {
                                "fields": {
                                    "id": {
                                        "type": "ID",
                                        "keyRaw": "id",
                                        "visible": true,
                                    },

                                    "name": {
                                        "type": "String",
                                        "keyRaw": "name",
                                        "visible": true,
                                    },

                                    "catalog": {
                                        "type": "IntegratedProviderCatalog",
                                        "keyRaw": "catalog",

                                        "selection": {
                                            "fields": {
                                                "logoUrl": {
                                                    "type": "String",
                                                    "keyRaw": "logoUrl",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "providerCreateInput": "ProviderCreateFromCatalogInput",
        },

        "types": {
            "ModelCatalogCustomizeInput": {
                "bodyDefaults": "ProviderBodyDefault",
                "cachedPrice": "ModelCatalogPriceInput",
                "capabilities": "ProviderModelCapability",
                "effortMapping": "ProviderEffortMapping",
                "headers": "ProviderHeader",
                "inputPrice": "ModelCatalogPriceInput",
                "limits": "ModelCatalogLimitsInput",
                "name": "String",
                "outputPrice": "ModelCatalogPriceInput",
                "path": "String",
                "protocol": "TextModelProtocol",
            },
            "ModelCatalogLimitsInput": {
                "context": "ContextTokens",
                "input": "ContextTokens",
                "output": "ContextTokens",
            },
            "ModelCatalogPriceInput": {
                "enabled": "Boolean",
                "value": "String",
            },
            "ProviderBodyDefault": {
                "key": "String",
                "value": "String",
            },
            "ProviderCatalogModelInput": {
                "configuration": "ModelCatalogCustomizeInput",
                "id": "String",
                "protocol": "TextModelProtocol",
            },
            "ProviderCreateFromCatalogInput": {
                "apiKey": "String",
                "baseUrl": "String",
                "headers": "ProviderHeader",
                "logoUploadId": "String",
                "logoUrl": "String",
                "models": "ProviderCatalogModelInput",
                "name": "String",
                "providerCatalogId": "String",
            },
            "ProviderEffortMapping": {
                "high": "String",
                "low": "String",
                "max": "String",
                "medium": "String",
                "xhigh": "String",
            },
            "ProviderHeader": {
                "key": "String",
                "value": "String",
            },
        },

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type ProviderProviderCreate = {
	readonly "input": ProviderProviderCreate$input;
	readonly "result": ProviderProviderCreate$result;
};

export type ProviderProviderCreate$result = {
	readonly integratedProviderCreate: {
		readonly node: {
			readonly id: string;
			readonly name: string;
			readonly catalog: {
				readonly logoUrl: string | null;
			};
		};
	};
};

export type ProviderProviderCreate$input = {
	providerCreateInput: ProviderCreateFromCatalogInput;
};

export type ProviderProviderCreate$optimistic = {
	readonly integratedProviderCreate?: {
		readonly node?: {
			readonly id?: string;
			readonly name?: string;
			readonly catalog?: {
				readonly logoUrl?: string | null;
			};
		};
	};
};

export type ProviderProviderCreate$unmasked = {
	readonly integratedProviderCreate: {
		readonly node: {
			readonly id: string;
			readonly name: string;
			readonly catalog: {
				readonly logoUrl: string | null;
				readonly __typename: "IntegratedProviderCatalog";
			};
			readonly __typename: "IntegratedProvider";
		};
		readonly __typename: "IntegratedProviderPayload";
	};
};

export type ProviderProviderCreate$artifact = typeof artifact

"HoudiniHash=4c9de540e7e903f60b1ba7cc3391c71fbd51f2186666c83377b9fc2d69e21d50"
